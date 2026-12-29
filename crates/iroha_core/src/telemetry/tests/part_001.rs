use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use iroha_config::parameters::actual::ConfidentialGas as ActualConfidentialGas;
use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair, PrivateKey, SignatureOf};
#[cfg(feature = "telemetry")]
use iroha_data_model::events::data::social::{
    SocialEvent, ViralEscrowCancelled, ViralEscrowCreated,
};
#[cfg(feature = "telemetry")]
use iroha_data_model::social::ViralEscrowRecord;
use iroha_data_model::{
    ChainId, Level, Registrable,
    account::{Account, AccountId},
    asset::{AssetDefinitionId, AssetId},
    block::consensus_v2::{NPOS_TAG, PERMISSIONED_TAG},
    consensus::VALIDATOR_SET_HASH_VERSION_V1,
    events::{
        data::space_directory::{SpaceDirectoryEvent, SpaceDirectoryManifestRevoked},
        time::{ExecutionTime, TimeEventFilter},
    },
    isi::{InstructionBox, Log, Register, Transfer},
    nexus::{
        AssetPermissionManifest, AxtPolicyBinding, AxtPolicyEntry, AxtPolicySnapshot, DataSpaceId,
        DataSpaceMetadata, LaneConfig, LaneId, ManifestVersion, UniversalAccountId,
    },
    oracle::KeyedHash,
    peer::{Peer, PeerId},
    prelude::TransactionBuilder,
    trigger::prelude::{Action, Repeats, Trigger, TriggerId},
};
#[cfg(feature = "telemetry")]
use iroha_data_model::{
    events::data::sorafs::SorafsProofHealthAlert, sorafs::capacity::ProviderId,
};
use iroha_primitives::{
    addr::{SocketAddr, socket_addr},
    time::{MockTimeHandle, TimeSource},
};
use iroha_telemetry::metrics::Collector;
use iroha_test_samples::gen_account_in;
use nonzero_ext::nonzero;
#[cfg(feature = "telemetry")]
use norito::streaming::{
    SyncDiagnostics, TelemetryAuditOutcome, TelemetryDecodeStats, TelemetryEncodeStats,
    TelemetryEnergyStats, TelemetryNetworkStats,
};
use tokio::task::spawn_blocking;

#[cfg(feature = "telemetry")]
use super::StreamingTelemetry;
use super::*;
use crate::{
    block::{BlockBuilder, CommittedBlock, NewBlock},
    governance::manifest::{GovernanceRules, LaneManifestRegistry, LaneManifestStatus},
    nexus::space_directory::{SpaceDirectoryManifestRecord, SpaceDirectoryManifestSet},
    pipeline::access::AccessSetSource,
    prelude::World,
    query::store::LiveQueryStore,
    state::StateReadOnly,
    sumeragi::{consensus, message::BlockMessage, network_topology::Topology, status},
    tx::AcceptedTransaction,
};

fn checked_keypair() -> KeyPair {
    KeyPair::try_random().expect("telemetry fixture key generation should succeed")
}

fn checked_keypair_with_algorithm(algorithm: Algorithm) -> KeyPair {
    KeyPair::try_random_with_algorithm(algorithm)
        .expect("telemetry algorithm-specific fixture key generation should succeed")
}

fn checked_peer_id() -> PeerId {
    PeerId::new(checked_keypair().public_key().clone())
}

fn test_telemetry(enabled: bool) -> (Arc<Metrics>, Telemetry) {
    let metrics = Arc::new(Metrics::default());
    let telemetry = Telemetry::new(Arc::clone(&metrics), enabled);
    (metrics, telemetry)
}

fn test_state_telemetry(enabled: bool) -> (Arc<Metrics>, StateTelemetry) {
    let metrics = Arc::new(Metrics::default());
    let telemetry = StateTelemetry::new(Arc::clone(&metrics), enabled);
    (metrics, telemetry)
}

#[test]
fn torii_http_metrics_expose_only_stable_route_labels() {
    let (metrics, telemetry) = test_telemetry(true);
    telemetry.observe_torii_http_request(
        "offline.operation",
        "/v1/offline/operations/{operation_id}",
        "public",
        "GET",
        StatusCode::NOT_FOUND,
        "application/json",
        "json",
        "offline_operation_not_found",
        Duration::from_millis(3),
        Some(0),
        Some(96),
    );

    assert_eq!(
        metrics
            .torii_http_requests_total
            .with_label_values(&[
                "offline.operation",
                "/v1/offline/operations/{operation_id}",
                "public",
                "json",
                "offline_operation_not_found",
                "application/json",
                "GET",
                "404",
            ])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .torii_http_request_bytes_total
            .with_label_values(&[
                "offline.operation",
                "/v1/offline/operations/{operation_id}",
                "public",
                "json",
                "application/json",
                "GET",
            ])
            .get(),
        0
    );
    assert_eq!(
        metrics
            .torii_http_response_bytes_total
            .with_label_values(&[
                "offline.operation",
                "/v1/offline/operations/{operation_id}",
                "public",
                "json",
                "offline_operation_not_found",
                "application/json",
                "GET",
                "404",
            ])
            .get(),
        96
    );

    let exposition = metrics.try_to_string().expect("encode metrics");
    assert!(exposition.contains("route_id=\"offline.operation\""));
    assert!(exposition.contains("route_template=\"/v1/offline/operations/{operation_id}\""));
    assert!(!exposition.contains("op_8f61d9a9"));
    assert!(!exposition.contains("cursor=eyJzbmFwc2hvdCI6"));
}

#[test]
fn checked_keypair_helpers_preserve_requested_algorithm() {
    assert_eq!(checked_keypair().algorithm(), Algorithm::default());
    assert_eq!(
        checked_keypair_with_algorithm(Algorithm::BlsNormal).algorithm(),
        Algorithm::BlsNormal
    );
}

#[tokio::test]
async fn metrics_returns_when_actor_not_running() {
    let telemetry = Telemetry::new(Arc::new(Metrics::default()), true);
    tokio::time::timeout(Duration::from_millis(100), telemetry.metrics())
        .await
        .expect("metrics() should not hang when the actor channel is closed");
}

#[test]
fn direct_torii_lane_admission_metric_records_without_actor() {
    let (metrics, telemetry) = test_telemetry(true);
    let histogram = metrics
        .torii_lane_admission_latency_seconds
        .with_label_values(&["0", "transaction"]);
    let before = histogram.get_sample_count();

    telemetry.observe_torii_lane_admission_latency("transaction", LaneId::SINGLE, 0.25);

    assert_eq!(histogram.get_sample_count(), before + 1);
}

#[test]
fn direct_torii_route_stage_metric_records_without_actor() {
    let (metrics, telemetry) = test_telemetry(true);
    let histogram = metrics
        .torii_route_stage_latency_seconds
        .with_label_values(&["query", "verify", "ok"]);
    let before = histogram.get_sample_count();

    telemetry.observe_torii_route_stage_latency("query", "verify", "ok", Duration::from_micros(25));

    assert_eq!(histogram.get_sample_count(), before + 1);
}

#[test]
fn direct_sorafs_orderbook_api_request_records_without_actor() {
    let (metrics, telemetry) = test_telemetry(true);
    let route = "/v1/sorafs/orderbook/orders";

    telemetry.record_sorafs_orderbook_api_request(route, true);

    assert_eq!(
        metrics
            .torii_sorafs_orderbook_api_requests_total
            .with_label_values(&["orders", "error"])
            .get(),
        1
    );

    telemetry.disable();
    telemetry.record_sorafs_orderbook_api_request(route, true);
    assert_eq!(
        metrics
            .torii_sorafs_orderbook_api_requests_total
            .with_label_values(&["orders", "error"])
            .get(),
        1
    );
}

#[test]
fn direct_sorafs_orderbook_projection_records_and_fails_closed_without_actor() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.record_sorafs_orderbook_finalized_projection(
        42,
        1_800_000_000,
        [1, 2, 0, 3, 0, 0, 0, 4],
        [[42, 5], [6, 7], [8, 9]],
        1,
        7,
        120,
        86_400,
        12,
        11,
    );
    assert_eq!(
        metrics
            .torii_sorafs_orderbook_finalized_projection_ready
            .get(),
        1
    );

    telemetry.record_sorafs_orderbook_finalized_projection_failure("query_failed");
    assert_eq!(
        metrics
            .torii_sorafs_orderbook_finalized_projection_ready
            .get(),
        0
    );
    assert_eq!(
        metrics
            .torii_sorafs_orderbook_finalized_projection_failures_total
            .with_label_values(&["query_failed"])
            .get(),
        1
    );

    telemetry.disable();
    telemetry.mark_sorafs_orderbook_finalized_projection_unready();
    telemetry.record_sorafs_orderbook_finalized_projection_failure("query_failed");
    assert_eq!(
        metrics
            .torii_sorafs_orderbook_finalized_projection_failures_total
            .with_label_values(&["query_failed"])
            .get(),
        1
    );
}

#[test]
fn direct_sorafs_gateway_compliance_metrics_record_without_actor() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.record_sorafs_gateway_compliance_request("promote", "success");
    telemetry.record_sorafs_gateway_compliance_serving_decision(
        "manifest_digest",
        "deny",
        "legal_safety_hold",
    );
    telemetry.record_sorafs_gateway_compliance_failure("serving", "expired_catalog");
    telemetry.record_sorafs_gateway_compliance_serving_catalog(Some(42), Some(1_800_003_600), true);

    assert_eq!(
        metrics
            .torii_sorafs_gateway_compliance_requests_total
            .with_label_values(&["promote", "success"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .torii_sorafs_gateway_compliance_serving_decisions_total
            .with_label_values(&["manifest_digest", "deny", "legal_safety_hold"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .torii_sorafs_gateway_compliance_failures_total
            .with_label_values(&["serving", "expired_catalog"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .torii_sorafs_gateway_compliance_serving_catalog_sequence
            .get(),
        42
    );
    assert_eq!(metrics.torii_sorafs_gateway_compliance_ready.get(), 1);

    telemetry.mark_sorafs_gateway_compliance_unready();
    assert_eq!(metrics.torii_sorafs_gateway_compliance_ready.get(), 0);

    telemetry.disable();
    telemetry.record_sorafs_gateway_compliance_request("promote", "success");
    telemetry.record_sorafs_gateway_compliance_failure("serving", "expired_catalog");
    telemetry.record_sorafs_gateway_compliance_serving_catalog(Some(84), None, true);
    assert_eq!(
        metrics
            .torii_sorafs_gateway_compliance_requests_total
            .with_label_values(&["promote", "success"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .torii_sorafs_gateway_compliance_failures_total
            .with_label_values(&["serving", "expired_catalog"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .torii_sorafs_gateway_compliance_serving_catalog_sequence
            .get(),
        42
    );
    assert_eq!(metrics.torii_sorafs_gateway_compliance_ready.get(), 0);
}

#[test]
fn direct_sorafs_reserve_projection_records_and_fails_closed_without_actor() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.record_sorafs_reserve_finalized_projection(&SorafsReserveFinalizedProjection {
        finalized_height: 42,
        lifecycle_stage_counts: [2, 0, 0, 0, 1],
        credit_principal_micro_xor: [120_000_000, 0, 0, 0, 7_000_000],
        credit_shortfall_micro_xor: [5_000_000, 0, 0, 0, 1_000_000],
        accrued_interest_micro_xor: [45_000, 0, 0, 0, 9_000],
        open_appeals: 3,
        custody_counts: [1, 2, 1],
        chain_reconciled_counts: [2, 1],
    });
    assert_eq!(
        metrics
            .torii_sorafs_reserve_finalized_projection_height
            .get(),
        42
    );
    assert_eq!(
        metrics
            .torii_sorafs_reserve_finalized_projection_ready
            .get(),
        1
    );
    telemetry.record_sorafs_reserve_service_request("top_up", "accepted");
    telemetry.inc_sorafs_reserve_service_rate_limit("top_up", "ingress");
    telemetry.record_sorafs_reserve_service_request(
        "attacker-controlled-route",
        "attacker-controlled-result",
    );
    telemetry.inc_sorafs_reserve_service_rate_limit(
        "attacker-controlled-route",
        "attacker-controlled-reason",
    );
    assert_eq!(
        metrics
            .torii_sorafs_reserve_service_requests_total
            .with_label_values(&["top_up", "accepted"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .torii_sorafs_reserve_service_rate_limit_total
            .with_label_values(&["top_up", "ingress"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .torii_sorafs_reserve_service_requests_total
            .with_label_values(&["unknown", "unknown"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .torii_sorafs_reserve_service_rate_limit_total
            .with_label_values(&["unknown", "unknown"])
            .get(),
        1
    );

    telemetry.record_sorafs_reserve_finalized_projection_failure();
    assert_eq!(
        metrics
            .torii_sorafs_reserve_finalized_projection_ready
            .get(),
        0
    );
    assert_eq!(
        metrics
            .torii_sorafs_reserve_finalized_projection_failure_total
            .get(),
        1
    );

    telemetry.disable();
    telemetry.record_sorafs_reserve_finalized_projection(&SorafsReserveFinalizedProjection {
        finalized_height: 84,
        lifecycle_stage_counts: [0; 5],
        credit_principal_micro_xor: [0; 5],
        credit_shortfall_micro_xor: [0; 5],
        accrued_interest_micro_xor: [0; 5],
        open_appeals: 0,
        custody_counts: [0; 3],
        chain_reconciled_counts: [0; 2],
    });
    telemetry.mark_sorafs_reserve_finalized_projection_unready();
    telemetry.record_sorafs_reserve_finalized_projection_failure();
    telemetry.record_sorafs_reserve_service_request("top_up", "accepted");
    telemetry.inc_sorafs_reserve_service_rate_limit("top_up", "ingress");
    assert_eq!(
        metrics
            .torii_sorafs_reserve_finalized_projection_height
            .get(),
        42
    );
    assert_eq!(
        metrics
            .torii_sorafs_reserve_finalized_projection_failure_total
            .get(),
        1
    );
    assert_eq!(
        metrics
            .torii_sorafs_reserve_service_requests_total
            .with_label_values(&["top_up", "accepted"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .torii_sorafs_reserve_service_rate_limit_total
            .with_label_values(&["top_up", "ingress"])
            .get(),
        1
    );
}

#[test]
fn direct_torii_query_snapshot_metric_records_request_latency_and_gas() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.observe_torii_query_snapshot("stored", Some(7.5), &[11, 13]);

    assert_eq!(
        metrics
            .torii_query_snapshot_requests
            .with_label_values(&["stored"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .torii_query_snapshot_first_batch_ms
            .with_label_values(&["stored"])
            .get_sample_count(),
        1
    );
    assert_eq!(
        metrics
            .torii_query_snapshot_gas_consumed_units_total
            .with_label_values(&["stored"])
            .get(),
        24
    );
}

#[tokio::test]
async fn commit_time_clamps_when_block_created_in_future() {
    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1_000));
    let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 2_000, 0);
    let report = BlockCommitReport::new(&header, &time_source);
    assert_eq!(report.commit_time, Duration::ZERO);
}

#[tokio::test]
async fn reconcile_last_reported_block_keeps_matching_report() {
    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1_000));
    let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 900, 0);
    let mut report = BlockCommitReport::new(&header, &time_source);

    let corrected = reconcile_last_reported_block_with_kura(&mut report, &header, &time_source);

    assert!(!corrected);
    assert_eq!(report.hash, header.hash());
    assert_eq!(report.height, 2);
    assert_eq!(report.commit_time, Duration::from_millis(100));
}

#[tokio::test]
async fn reconcile_last_reported_block_uses_kura_block_on_hash_mismatch() {
    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1_000));
    let stale_header = BlockHeader::new(nonzero!(2_u64), None, None, None, 900, 0);
    let persisted_header = BlockHeader::new(nonzero!(2_u64), None, None, None, 800, 0);
    let mut report = BlockCommitReport::new(&stale_header, &time_source);

    let corrected =
        reconcile_last_reported_block_with_kura(&mut report, &persisted_header, &time_source);

    assert!(corrected);
    assert_eq!(report.hash, persisted_header.hash());
    assert_eq!(report.height, 2);
    assert_eq!(report.commit_time, Duration::from_millis(200));
}

#[tokio::test]
async fn metrics_sync_reconciles_last_reported_block_without_blocking_runtime() {
    let sut = SystemUnderTest::new();
    let block = sut.commit_block(sut.create_block());
    let header = block.as_ref().header();
    let stale_header = BlockHeader::new(
        header.height(),
        None,
        None,
        None,
        u64::try_from(header.creation_time().as_millis()).expect("time should fit into u64") + 1,
        0,
    );

    {
        let mut lock = sut.telemetry.last_reported_block.write().await;
        *lock = Some(BlockCommitReport::new(&stale_header, &sut.time_source));
    }

    sut.force_sync().await;

    let report = sut
        .telemetry
        .last_reported_block
        .read()
        .await
        .expect("telemetry sync should preserve a commit report");
    assert_eq!(report.hash, header.hash());
    assert_eq!(
        report.height,
        usize::try_from(header.height().get()).expect("height should fit into usize")
    );
}

#[test]
fn commit_signature_totals_metrics_updated() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.set_commit_signature_totals(5, 3, 2, 4);

    assert_eq!(metrics.sumeragi_commit_signatures_present.get(), 5);
    assert_eq!(metrics.sumeragi_commit_signatures_counted.get(), 3);
    assert_eq!(metrics.sumeragi_commit_signatures_set_b.get(), 2);
    assert_eq!(metrics.sumeragi_commit_signatures_required.get(), 4);
}

#[test]
fn da_chunking_latency_metrics_updated() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.observe_da_chunking_seconds(0.25);

    assert_eq!(metrics.torii_da_chunking_seconds.get_sample_count(), 1);
}

#[test]
fn commit_qc_summary_metrics_updated() {
    let (metrics, telemetry) = test_telemetry(true);

    let peer_a = checked_peer_id();
    let peer_b = checked_peer_id();
    let validator_set = vec![peer_a, peer_b];
    let validator_set_hash = HashOf::new(&validator_set);
    let block_hash = HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0xAB; 32]));
    let cert = Qc {
        phase: consensus::Phase::Commit,
        subject_block_hash: block_hash,
        parent_state_root: iroha_crypto::Hash::prehashed([0u8; iroha_crypto::Hash::LENGTH]),
        post_state_root: iroha_crypto::Hash::prehashed([0u8; iroha_crypto::Hash::LENGTH]),
        height: 42,
        view: 7,
        epoch: 1,
        chain_order_hash: crate::sumeragi::consensus::default_chain_order_hash(),
        rechain_seq: 0,
        mode_tag: consensus::PERMISSIONED_TAG.to_string(),
        highest_qc: None,
        validator_set_hash,
        validator_set_hash_version: VALIDATOR_SET_HASH_VERSION_V1,
        validator_set: validator_set.clone(),
        aggregate: consensus::QcAggregate {
            signers_bitmap: Vec::new(),
            bls_aggregate_signature: Vec::new(),
        },
    };

    telemetry.set_commit_qc_summary(&cert);

    assert_eq!(metrics.sumeragi_commit_qc_height.get(), 42);
    assert_eq!(metrics.sumeragi_commit_qc_view.get(), 7);
    assert_eq!(metrics.sumeragi_commit_qc_epoch.get(), 1);
    assert_eq!(metrics.sumeragi_commit_qc_signatures_total.get(), 0);
    assert_eq!(metrics.sumeragi_commit_qc_validator_set_len.get(), 2);
}

#[test]
fn isi_metrics_record_when_enabled() {
    let (metrics, telemetry) = test_state_telemetry(true);

    telemetry.record_isi_total("register_domain");
    telemetry.record_isi_success("register_domain");
    telemetry.record_isi_time("register_domain", Duration::from_millis(42));

    assert_eq!(
        metrics
            .isi
            .with_label_values(&["register_domain", "total"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .isi
            .with_label_values(&["register_domain", "success"])
            .get(),
        1
    );
    let histogram = metrics.isi_times.with_label_values(&["register_domain"]);
    assert_eq!(histogram.get_sample_count(), 1);
    assert_eq!(histogram.get_sample_sum(), 42.0);
}

#[test]
fn isi_metrics_skip_when_disabled() {
    let (metrics, telemetry) = test_state_telemetry(false);

    telemetry.record_isi_total("register_domain");
    telemetry.record_isi_success("register_domain");
    telemetry.record_isi_time("register_domain", Duration::from_millis(42));

    assert_eq!(
        metrics
            .isi
            .with_label_values(&["register_domain", "total"])
            .get(),
        0
    );
    assert_eq!(
        metrics
            .isi
            .with_label_values(&["register_domain", "success"])
            .get(),
        0
    );
    let histogram = metrics.isi_times.with_label_values(&["register_domain"]);
    assert_eq!(histogram.get_sample_count(), 0);
}

#[test]
fn block_sync_roster_source_metric_increments() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_block_sync_roster_source("commit_roster_journal");
    telemetry.note_block_sync_roster_source("commit_roster_journal");

    assert_eq!(
        metrics
            .sumeragi_block_sync_roster_source_total
            .with_label_values(&["commit_roster_journal"])
            .get(),
        2
    );
}

#[test]
fn view_change_cause_metric_increments_for_validation_reject() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_view_change_cause("validation_reject");
    telemetry.note_view_change_cause("validation_reject");

    assert_eq!(
        metrics
            .sumeragi_view_change_cause_total
            .with_label_values(&["validation_reject"])
            .get(),
        2
    );
    let ts = metrics
        .sumeragi_view_change_cause_last_timestamp_ms
        .with_label_values(&["validation_reject"])
        .get();
    assert!(
        ts > 0,
        "view-change cause gauge should record a timestamp for validation_reject"
    );
}

#[test]
fn block_sync_roster_drop_metric_increments() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_block_sync_roster_drop("missing");

    assert_eq!(
        metrics
            .sumeragi_block_sync_roster_drop_total
            .with_label_values(&["missing"])
            .get(),
        1
    );
}

#[test]
fn consensus_message_handling_metric_increments() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_consensus_message_handling("block_created", "dropped", "hint_mismatch");
    telemetry.note_consensus_message_handling("block_created", "dropped", "hint_mismatch");

    assert_eq!(
        metrics
            .sumeragi_consensus_message_handling_total
            .with_label_values(&["block_created", "dropped", "hint_mismatch"])
            .get(),
        2
    );
}

#[test]
fn block_sync_unsolicited_share_blocks_metric_increments() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_block_sync_unsolicited_share_blocks_drop();
    telemetry.note_block_sync_unsolicited_share_blocks_drop();

    assert_eq!(
        metrics
            .sumeragi_block_sync_share_blocks_unsolicited_total
            .get(),
        2
    );
}

#[test]
fn settlement_conversion_metrics_update_when_enabled() {
    let (metrics, telemetry) = test_state_telemetry(true);
    telemetry.inc_settlement_conversion_total("lane-1", "ds-9", "61CtjvNd9T3THAR65GsMVHr82Bjc", 3);
    telemetry.inc_settlement_haircut_total("lane-1", "ds-9", 2_000_000);

    let conversions = metrics
        .settlement_conversion_total
        .with_label_values(&["lane-1", "ds-9", "61CtjvNd9T3THAR65GsMVHr82Bjc"])
        .get();
    assert_eq!(conversions, 3);

    let haircut = metrics
        .settlement_haircut_total
        .with_label_values(&["lane-1", "ds-9"])
        .get();
    assert!(
        (haircut - (2_000_000_f64 / 1_000_000.0)).abs() < f64::EPSILON,
        "haircut counter records XOR units"
    );
}

#[cfg(feature = "telemetry")]
#[allow(clippy::too_many_lines)]
#[test]
fn tx_gossip_caps_and_status_cached() {
    let (metrics, telemetry) = test_state_telemetry(true);

    telemetry.record_tx_gossip_caps(
        2_048,
        Some(3),
        None,
        true,
        DataspaceGossipFallback::UsePublicOverlay,
        RestrictedPublicPayload::Refuse,
        std::time::Duration::from_secs(2),
        std::time::Duration::from_secs(5),
    );

    assert_eq!(metrics.tx_gossip_frame_cap_bytes.get(), 2_048);
    assert_eq!(metrics.tx_gossip_public_target_cap.get(), 3);
    assert_eq!(metrics.tx_gossip_restricted_target_cap.get(), 0);
    assert_eq!(metrics.tx_gossip_public_target_reshuffle_ms.get(), 2_000);
    assert_eq!(
        metrics.tx_gossip_restricted_target_reshuffle_ms.get(),
        5_000
    );
    assert_eq!(metrics.tx_gossip_restricted_public_policy.get(), 0);
    assert_eq!(metrics.tx_gossip_drop_unknown_dataspace.get(), 1);
    assert_eq!(metrics.tx_gossip_restricted_fallback.get(), 1);
    let caps = metrics
        .tx_gossip_caps
        .read()
        .expect("tx gossip caps cache poisoned")
        .clone();
    assert_eq!(caps.public_target_reshuffle_ms, Some(2_000));
    assert_eq!(caps.restricted_target_reshuffle_ms, Some(5_000));
    assert_eq!(caps.restricted_public_policy, "refuse");
    assert_eq!(caps.restricted_fallback, "public_overlay");
    assert!(caps.drop_unknown_dataspace);

    let dataspace = DataSpaceId::new(7);
    let lane = LaneId::new(2);
    let peer_id = checked_peer_id();
    let targets = vec![peer_id];
    telemetry.record_tx_gossip_attempt(
        GossipPlane::Restricted,
        dataspace,
        &[lane],
        &targets,
        Some(nonzero!(3usize)),
        true,
        Some("restricted_public_overlay_forward"),
        true,
        Some("public_overlay"),
        2,
        128,
    );

    let sent = metrics
        .tx_gossip_sent_total
        .with_label_values(&["restricted", "7"])
        .get();
    assert_eq!(sent, 1);
    let targets = metrics
        .tx_gossip_targets
        .with_label_values(&["restricted", "7"])
        .get();
    assert_eq!(targets, 1);
    let fallback_forward = metrics
        .tx_gossip_fallback_total
        .with_label_values(&["restricted", "7", "public_overlay"])
        .get();
    assert_eq!(fallback_forward, 1);

    let status = metrics
        .tx_gossip_status
        .read()
        .expect("tx gossip status cache poisoned")
        .clone();
    assert_eq!(status.len(), 1);
    let entry = &status[0];
    assert_eq!(entry.dataspace_id, 7);
    assert_eq!(entry.lane_ids, vec![lane.as_u32()]);
    assert_eq!(entry.targets, 1);
    assert!(entry.fallback_used);
    assert_eq!(entry.target_cap, 3);
    assert_eq!(entry.batch_txs, 2);
    assert_eq!(entry.frame_bytes, 128);
    assert_eq!(entry.outcome, "sent");
    assert_eq!(
        entry.reason.as_deref(),
        Some("restricted_public_overlay_forward")
    );
    assert_eq!(entry.fallback_surface.as_deref(), Some("public_overlay"));
    assert_eq!(entry.target_peers.len(), 1);

    telemetry.record_tx_gossip_attempt(
        GossipPlane::Restricted,
        dataspace,
        &[lane],
        &[],
        Some(nonzero!(3usize)),
        false,
        Some("no_restricted_targets"),
        true,
        Some("public_overlay"),
        0,
        0,
    );
    let dropped = metrics
        .tx_gossip_dropped_total
        .with_label_values(&["restricted", "7", "no_restricted_targets"])
        .get();
    assert_eq!(dropped, 1);
    let targets_after = metrics
        .tx_gossip_targets
        .with_label_values(&["restricted", "7"])
        .get();
    assert_eq!(targets_after, 0);
    let fallback_drop = metrics
        .tx_gossip_fallback_total
        .with_label_values(&["restricted", "7", "public_overlay"])
        .get();
    assert_eq!(fallback_drop, 2);
    let status = metrics
        .tx_gossip_status
        .read()
        .expect("tx gossip status cache poisoned")
        .clone();
    assert_eq!(status.len(), 1);
    assert_eq!(status[0].reason.as_deref(), Some("no_restricted_targets"));
    assert!(status[0].fallback_used);
    assert_eq!(status[0].outcome, "dropped");
}

#[cfg(feature = "telemetry")]
#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn status_exposes_tx_gossip_targets_with_aliases() {
    use iroha_data_model::{
        nexus::{
            DataSpaceCatalog, DataSpaceId, DataSpaceMetadata, LaneCatalog, LaneConfig, LaneId,
            LaneVisibility,
        },
        peer::PeerId,
    };
    use iroha_telemetry::metrics::Status;
    use iroha_test_samples::PEER_KEYPAIR;
    use nonzero_ext::nonzero;

    use super::StateTelemetry;

    let (metrics, telemetry) = test_state_telemetry(true);

    let lane_catalog = LaneCatalog::new(
        nonzero!(2_u32),
        vec![
            LaneConfig {
                id: LaneId::new(0),
                dataspace_id: DataSpaceId::new(7),
                alias: "restricted-alpha".to_owned(),
                visibility: LaneVisibility::Restricted,
                ..LaneConfig::default()
            },
            LaneConfig {
                id: LaneId::new(1),
                dataspace_id: DataSpaceId::new(9),
                alias: "restricted-beta".to_owned(),
                visibility: LaneVisibility::Restricted,
                ..LaneConfig::default()
            },
        ],
    )
    .expect("lane catalog");
    let dataspace_catalog = DataSpaceCatalog::new(vec![
        DataSpaceMetadata {
            id: DataSpaceId::new(7),
            alias: "alpha".to_owned(),
            description: Some("restricted alpha".to_owned()),
            fault_tolerance: 1,
        },
        DataSpaceMetadata {
            id: DataSpaceId::new(9),
            alias: "beta".to_owned(),
            description: None,
            fault_tolerance: 1,
        },
    ])
    .expect("dataspace catalog");
    telemetry.set_nexus_catalogs(&lane_catalog, &dataspace_catalog);

    let peer = PeerId::new(PEER_KEYPAIR.public_key().clone());
    telemetry.record_tx_gossip_attempt(
        GossipPlane::Restricted,
        DataSpaceId::new(7),
        &[LaneId::new(0)],
        &[peer],
        Some(nonzero!(3usize)),
        true,
        None,
        false,
        None,
        2,
        256,
    );
    telemetry.record_tx_gossip_attempt(
        GossipPlane::Restricted,
        DataSpaceId::new(9),
        &[LaneId::new(1)],
        &[],
        Some(nonzero!(2usize)),
        false,
        Some("no_restricted_targets"),
        true,
        Some("public_overlay"),
        0,
        0,
    );

    let status = Status::from(&*telemetry);

    let alpha = status
        .tx_gossip
        .targets
        .iter()
        .find(|entry| entry.dataspace_id == 7)
        .expect("alpha dataspace entry");
    assert_eq!(alpha.dataspace_alias.as_deref(), Some("alpha"));
    assert_eq!(alpha.lane_ids, vec![0]);
    assert_eq!(alpha.targets, 1);
    assert_eq!(alpha.target_peers.len(), 1);
    assert_eq!(alpha.outcome, "sent");
    assert!(!alpha.fallback_used);
    assert!(alpha.reason.is_none());

    let beta = status
        .tx_gossip
        .targets
        .iter()
        .find(|entry| entry.dataspace_id == 9)
        .expect("beta dataspace entry");
    assert_eq!(beta.dataspace_alias.as_deref(), Some("beta"));
    assert_eq!(beta.lane_ids, vec![1]);
    assert_eq!(beta.targets, 0);
    assert_eq!(beta.outcome, "dropped");
    assert_eq!(beta.reason.as_deref(), Some("no_restricted_targets"));
    assert!(beta.fallback_used);
    assert_eq!(beta.fallback_surface.as_deref(), Some("public_overlay"));
    assert_eq!(beta.target_cap, 2);
    assert_eq!(beta.batch_txs, 0);
    assert_eq!(beta.frame_bytes, 0);
}

#[test]
fn settlement_conversion_metrics_skip_when_disabled() {
    let (metrics, telemetry) = test_state_telemetry(false);
    telemetry.inc_settlement_conversion_total("lane-2", "ds-4", "61CtjvNd9T3THAR65GsMVHr82Bjc", 5);
    telemetry.inc_settlement_haircut_total("lane-2", "ds-4", 5_000_000);

    let conversions = metrics
        .settlement_conversion_total
        .with_label_values(&["lane-2", "ds-4", "61CtjvNd9T3THAR65GsMVHr82Bjc"])
        .get();
    assert_eq!(
        conversions, 0,
        "disabled telemetry does not increment conversion counters"
    );
    let haircut = metrics
        .settlement_haircut_total
        .with_label_values(&["lane-2", "ds-4"])
        .get();
    assert!(
        (haircut - 0.0).abs() < f64::EPSILON,
        "disabled telemetry does not increment haircut counters"
    );
}

#[test]
fn missing_block_fetch_telemetry_records_metrics() {
    let (metrics, telemetry) = test_telemetry(true);
    telemetry.note_missing_block_fetch(
        MissingBlockFetchOutcome::Requested,
        3,
        Duration::from_millis(25),
        Some(MissingBlockFetchTargetKind::Signers),
    );

    let requested = metrics
        .sumeragi_missing_block_fetch_total
        .with_label_values(&["requested"])
        .get();
    assert_eq!(requested, 1);
    assert_eq!(
        metrics
            .sumeragi_missing_block_fetch_targets
            .get_sample_sum(),
        3.0
    );
    let targets = metrics
        .sumeragi_missing_block_fetch_target_total
        .with_label_values(&["signers"])
        .get();
    assert_eq!(targets, 1);
    assert_eq!(
        metrics
            .sumeragi_missing_block_fetch_dwell_ms
            .get_sample_sum(),
        25.0
    );
}

#[test]
fn validation_reject_telemetry_tracks_last_details() {
    let (metrics, mut telemetry) = test_telemetry(true);
    let (_handle, time_source) = TimeSource::new_mock(Duration::from_millis(1500));
    telemetry.time_source = time_source;

    telemetry.note_validation_reject("prev_height", 7, 3);

    assert_eq!(
        metrics
            .sumeragi_validation_reject_total
            .with_label_values(&["prev_height"])
            .get(),
        1
    );
    assert_eq!(
        metrics.sumeragi_validation_reject_last_reason.get(),
        4,
        "prev_height should map to code 4"
    );
    assert_eq!(metrics.sumeragi_validation_reject_last_height.get(), 7);
    assert_eq!(metrics.sumeragi_validation_reject_last_view.get(), 3);
    assert_eq!(
        metrics.sumeragi_validation_reject_last_timestamp_ms.get(),
        1500
    );
}

#[test]
fn missing_block_retry_window_gauge_updates() {
    let (metrics, telemetry) = test_telemetry(true);
    telemetry.set_missing_block_retry_window_ms(250);

    assert_eq!(metrics.sumeragi_missing_block_retry_window_ms.get(), 250);
}

#[test]
fn missing_block_inflight_gauges_update_counts_and_oldest() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.set_missing_block_inflight(2, 75);

    assert_eq!(metrics.sumeragi_missing_block_requests.get(), 2);
    assert_eq!(metrics.sumeragi_missing_block_oldest_ms.get(), 75);
}

#[test]
fn missing_block_dwell_histogram_records_observation() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.observe_missing_block_dwell(Duration::from_millis(12));

    assert_eq!(
        metrics.sumeragi_missing_block_dwell_ms.get_sample_count(),
        1
    );
    assert_eq!(
        metrics.sumeragi_missing_block_dwell_ms.get_sample_sum(),
        12.0
    );
}

#[test]
fn kura_store_failure_metrics_increment_by_outcome() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.inc_kura_store_failure("retry");
    telemetry.inc_kura_store_failure("abort");

    assert_eq!(
        metrics
            .sumeragi_kura_store_failures_total
            .with_label_values(&["retry"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_kura_store_failures_total
            .with_label_values(&["abort"])
            .get(),
        1
    );
}

#[test]
fn kura_store_retry_gauges_record_attempt_and_backoff() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.set_kura_store_retry(2, 40);

    assert_eq!(metrics.sumeragi_kura_store_last_retry_attempt.get(), 2);
    assert_eq!(metrics.sumeragi_kura_store_last_retry_backoff_ms.get(), 40);

    let disabled = Telemetry::new(metrics.clone(), false);
    disabled.set_kura_store_retry(5, 99);

    assert_eq!(metrics.sumeragi_kura_store_last_retry_attempt.get(), 2);
    assert_eq!(metrics.sumeragi_kura_store_last_retry_backoff_ms.get(), 40);
}

#[test]
fn da_gate_reason_metrics_update_counters_and_gauges() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_da_gate_block(GateReason::MissingLocalData);
    telemetry.set_da_gate_last_reason(Some(GateReason::ManifestGuard {
        lane: LaneId::new(1),
        epoch: 7,
        sequence: 3,
        kind: crate::sumeragi::da::ManifestGateKind::HashMismatch,
    }));
    assert_eq!(metrics.sumeragi_da_gate_last_reason.get(), 4);
    telemetry.set_da_gate_last_reason(None);

    assert_eq!(
        metrics
            .sumeragi_da_gate_block_total
            .with_label_values(&["missing_local_data"])
            .get(),
        1
    );
    assert_eq!(
        metrics.sumeragi_da_gate_last_reason.get(),
        0,
        "clearing the gate reason should reset the gauge to zero"
    );
}

#[test]
fn da_gate_satisfaction_metrics_record_transitions() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_da_gate_satisfaction(GateSatisfaction::MissingDataRecovered);
    telemetry.note_da_gate_satisfaction(GateSatisfaction::ManifestGuardRecovered);

    assert_eq!(
        metrics
            .sumeragi_da_gate_satisfied_total
            .with_label_values(&["missing_data_recovered"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_da_gate_satisfied_total
            .with_label_values(&["manifest_guard_recovered"])
            .get(),
        1
    );
    assert_eq!(metrics.sumeragi_da_gate_last_satisfied.get(), 2);
}

#[test]
fn manifest_guard_metrics_record_outcomes() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_da_manifest_guard(ManifestGuardResult::Allowed, ManifestGuardReason::Ok);
    telemetry.note_da_manifest_guard(ManifestGuardResult::Rejected, ManifestGuardReason::Missing);

    assert_eq!(
        metrics
            .sumeragi_da_manifest_guard_total
            .with_label_values(&["allowed", "ok"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_da_manifest_guard_total
            .with_label_values(&["rejected", "missing"])
            .get(),
        1
    );
}

#[test]
fn da_spool_cache_metrics_record_hits_and_misses() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_da_spool_cache(DaSpoolCacheKind::Commitments, CacheResult::Miss);
    telemetry.note_da_spool_cache(DaSpoolCacheKind::Commitments, CacheResult::Hit);
    telemetry.note_da_spool_cache(DaSpoolCacheKind::Receipts, CacheResult::Hit);

    assert_eq!(
        metrics
            .sumeragi_da_spool_cache_total
            .with_label_values(&["commitments", "miss"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_da_spool_cache_total
            .with_label_values(&["commitments", "hit"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_da_spool_cache_total
            .with_label_values(&["receipts", "hit"])
            .get(),
        1
    );
}

#[test]
fn rbc_initial_chunk_target_metrics_record_outcomes() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.add_rbc_initial_chunk_targets("rs16", "data_plus_one", 10, 7, 3);

    assert_eq!(
        metrics
            .sumeragi_rbc_initial_chunk_targets_total
            .with_label_values(&["rs16", "data_plus_one", "planned"])
            .get(),
        10
    );
    assert_eq!(
        metrics
            .sumeragi_rbc_initial_chunk_targets_total
            .with_label_values(&["rs16", "data_plus_one", "posted"])
            .get(),
        7
    );
    assert_eq!(
        metrics
            .sumeragi_rbc_initial_chunk_targets_total
            .with_label_values(&["rs16", "data_plus_one", "skipped"])
            .get(),
        3
    );
}

#[test]
fn da_manifest_cache_metrics_record_hits_and_misses() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_da_manifest_cache(CacheResult::Miss);
    telemetry.note_da_manifest_cache(CacheResult::Hit);

    assert_eq!(
        metrics
            .sumeragi_da_manifest_cache_total
            .with_label_values(&["miss"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_da_manifest_cache_total
            .with_label_values(&["hit"])
            .get(),
        1
    );
}

#[test]
fn pin_intent_spool_metrics_record_outcomes() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_da_pin_intent_spool(
        PinIntentSpoolResult::Dropped,
        PinIntentSpoolReason::ZeroManifest,
    );
    telemetry.note_da_pin_intent_spool(
        PinIntentSpoolResult::Dropped,
        PinIntentSpoolReason::SealedDuplicate,
    );
    let oversized = DaPinIntentValidationError::BundleTooLarge { len: 2, max: 1 };
    let oversized_reason = PinIntentSpoolReason::from(&oversized);
    assert_eq!(oversized_reason, PinIntentSpoolReason::BundleTooLarge);
    telemetry.note_da_pin_intent_spool(PinIntentSpoolResult::Dropped, oversized_reason);
    telemetry.note_da_pin_intent_spool(PinIntentSpoolResult::Kept, PinIntentSpoolReason::Kept);

    assert_eq!(
        metrics
            .sumeragi_da_pin_intent_spool_total
            .with_label_values(&["dropped", "zero_manifest"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_da_pin_intent_spool_total
            .with_label_values(&["dropped", "sealed_duplicate"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_da_pin_intent_spool_total
            .with_label_values(&["dropped", "bundle_too_large"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_da_pin_intent_spool_total
            .with_label_values(&["kept", "kept"])
            .get(),
        1
    );
}

#[test]
fn qc_validation_error_counter_increments_by_reason() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_qc_validation_error("invalid_signature");

    assert_eq!(
        metrics
            .sumeragi_qc_validation_errors_total
            .with_label_values(&["invalid_signature"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_qc_validation_errors_total
            .with_label_values(&["missing_votes"])
            .get(),
        0
    );
}

#[test]
fn qc_signer_count_histogram_records_counts() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_qc_signer_counts("commit", 5, 3);

    let present = metrics
        .sumeragi_qc_signer_counts
        .with_label_values(&["commit", "present"]);
    let counted = metrics
        .sumeragi_qc_signer_counts
        .with_label_values(&["commit", "counted"]);
    assert_eq!(present.get_sample_count(), 1);
    assert_eq!(present.get_sample_sum(), 5.0);
    assert_eq!(counted.get_sample_count(), 1);
    assert_eq!(counted.get_sample_sum(), 3.0);
}

#[test]
fn invalid_signature_counter_tracks_outcomes() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.inc_invalid_signature("vote", "logged");
    telemetry.inc_invalid_signature("vote", "throttled");

    assert_eq!(
        metrics
            .sumeragi_invalid_signature_total
            .with_label_values(&["vote", "logged"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .sumeragi_invalid_signature_total
            .with_label_values(&["vote", "throttled"])
            .get(),
        1
    );
}

#[test]
fn axt_policy_reject_counter_increments_by_reason() {
    let (metrics, telemetry) = test_telemetry(true);
    let lane = LaneId::new(3);

    telemetry.note_axt_policy_reject(lane, AxtRejectReason::Lane, 7);
    assert_eq!(
        metrics
            .axt_policy_reject_total
            .with_label_values(&["3", "lane"])
            .get(),
        1
    );

    telemetry.disable();
    telemetry.note_axt_policy_reject(lane, AxtRejectReason::Manifest, 7);
    assert_eq!(
        metrics
            .axt_policy_reject_total
            .with_label_values(&["3", "manifest"])
            .get(),
        0,
        "disabled telemetry must not record additional rejects"
    );
}

#[test]
fn axt_policy_reject_snapshot_tracks_reason_and_version() {
    let metrics = Arc::new(Metrics::default());
    let telemetry = StateTelemetry::new(metrics, true);
    let lane = LaneId::new(5);

    telemetry.note_axt_policy_reject(lane, AxtRejectReason::Expiry, 42);
    let snapshot = telemetry
        .axt_policy_reject_snapshot()
        .expect("snapshot recorded");
    assert_eq!(snapshot.lane, lane);
    assert_eq!(snapshot.reason, AxtRejectReason::Expiry);
    assert_eq!(snapshot.snapshot_version, 42);

    let dsid = DataSpaceId::new(99);
    telemetry.set_axt_reject_hint(dsid, lane, 5, 7, AxtRejectReason::HandleEra);
    let entry = AxtPolicyBinding {
        dsid,
        policy: AxtPolicyEntry {
            manifest_root: [1; 32],
            target_lane: lane,
            min_handle_era: 5,
            min_sub_nonce: 7,
            current_slot: 0,
        },
    };
    let entries = vec![entry];
    let policy_version = AxtPolicySnapshot::compute_version(&entries);
    telemetry.set_axt_policy_snapshot_version(&AxtPolicySnapshot {
        version: policy_version,
        entries,
    });
    telemetry.set_axt_proof_cache_state(dsid, "hit", [1; 32], 3, Some(4));
    let debug_status = telemetry.axt_debug_status();
    assert_eq!(debug_status.policy_snapshot_version, policy_version);
    assert_eq!(
        debug_status.last_reject.as_ref().map(|r| r.reason),
        Some(AxtRejectReason::Expiry)
    );
    assert_eq!(debug_status.hints.len(), 1);
    assert_eq!(debug_status.cache.len(), 1);

    telemetry.note_axt_policy_reject(lane, AxtRejectReason::Budget, 0);
    let empty_snapshot_reject = telemetry
        .axt_policy_reject_snapshot()
        .expect("zero-version rejection recorded");
    assert_eq!(
        empty_snapshot_reject.snapshot_version, 0,
        "the exact empty-snapshot version must not fall back to a cached non-zero version"
    );
}

#[test]
fn axt_policy_snapshot_cache_events_respect_enabled_flag() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_axt_policy_snapshot_cache_event("cache_hit");
    assert_eq!(
        metrics
            .axt_policy_snapshot_cache_events_total
            .with_label_values(&["cache_hit"])
            .get(),
        1
    );

    telemetry.disable();
    telemetry.note_axt_policy_snapshot_cache_event("cache_miss");
    assert_eq!(
        metrics
            .axt_policy_snapshot_cache_events_total
            .with_label_values(&["cache_miss"])
            .get(),
        0,
        "disabled telemetry must not record cache misses"
    );
}

#[test]
fn axt_proof_cache_events_respect_enabled_flag() {
    let (metrics, telemetry) = test_telemetry(true);

    telemetry.note_axt_proof_cache_event("hit");
    assert_eq!(
        metrics
            .axt_proof_cache_events_total
            .with_label_values(&["hit"])
            .get(),
        1
    );

    telemetry.disable();
    telemetry.note_axt_proof_cache_event("miss");
    assert_eq!(
        metrics
            .axt_proof_cache_events_total
            .with_label_values(&["miss"])
            .get(),
        0,
        "disabled telemetry must not record cache misses"
    );
}

#[test]
fn axt_proof_cache_state_tracks_entries() {
    let (metrics, telemetry) = test_telemetry(true);
    let dsid = DataSpaceId::new(5);
    let manifest_root = [0xAA; 32];
    let labels = ["5", "miss", &hex::encode(manifest_root), "7"];

    telemetry.set_axt_proof_cache_state(dsid, "miss", manifest_root, 7, Some(30));
    assert_eq!(
        metrics
            .axt_proof_cache_state
            .with_label_values(&labels)
            .get(),
        30
    );

    telemetry.clear_axt_proof_cache_state(dsid, "miss", manifest_root, 7);
    assert_eq!(
        metrics
            .axt_proof_cache_state
            .with_label_values(&labels)
            .get(),
        0
    );
}

#[test]
fn state_telemetry_tracks_axt_proof_cache_snapshot() {
    let (metrics, telemetry) = test_state_telemetry(true);
    let dsid = DataSpaceId::new(6);
    let manifest_root = [0xBC; 32];
    let labels = ["6", "cleared", &hex::encode(manifest_root), "4"];

    telemetry.set_axt_proof_cache_state(dsid, "miss", manifest_root, 4, Some(12));
    let snapshot = telemetry.axt_proof_cache_status_snapshot();
    assert_eq!(snapshot.len(), 1);
    let entry = &snapshot[0];
    assert_eq!(entry.dataspace, dsid);
    assert_eq!(entry.status, "miss");
    assert_eq!(entry.manifest_root, Some(manifest_root));
    assert_eq!(entry.verified_slot, 4);
    assert_eq!(entry.expiry_slot, Some(12));

    telemetry.clear_axt_proof_cache_state(dsid, "miss", manifest_root, 4);
    let snapshot = telemetry.axt_proof_cache_status_snapshot();
    assert_eq!(snapshot.len(), 1);
    let entry = &snapshot[0];
    assert_eq!(entry.dataspace, dsid);
    assert_eq!(entry.status, "cleared");
    assert_eq!(entry.manifest_root, Some(manifest_root));
    assert_eq!(entry.verified_slot, 4);
    assert_eq!(entry.expiry_slot, None);

    assert_eq!(
        metrics
            .axt_proof_cache_state
            .with_label_values(&labels)
            .get(),
        0
    );
}

#[test]
fn axt_policy_snapshot_version_tracks_hash() {
    let (metrics, telemetry) = test_telemetry(true);
    let entries = vec![
        AxtPolicyBinding {
            dsid: DataSpaceId::new(7),
            policy: AxtPolicyEntry {
                manifest_root: [0x11; 32],
                target_lane: LaneId::new(3),
                min_handle_era: 4,
                min_sub_nonce: 2,
                current_slot: 9,
            },
        },
        AxtPolicyBinding {
            dsid: DataSpaceId::new(8),
            policy: AxtPolicyEntry {
                manifest_root: [0x22; 32],
                target_lane: LaneId::new(4),
                min_handle_era: 5,
                min_sub_nonce: 3,
                current_slot: 10,
            },
        },
    ];
    let snapshot = AxtPolicySnapshot {
        version: AxtPolicySnapshot::compute_version(&entries),
        entries,
    };

    telemetry.set_axt_policy_snapshot_version(&snapshot);

    let expected = snapshot.version;

    assert_eq!(metrics.axt_policy_snapshot_version.get(), expected);

    telemetry.disable();
    telemetry.set_axt_policy_snapshot_version(&AxtPolicySnapshot::default());
    assert_eq!(
        metrics.axt_policy_snapshot_version.get(),
        expected,
        "disabled telemetry must not change the recorded version"
    );
}

struct SystemUnderTest {
    telemetry: Telemetry,
    _child: Child,
    online_peers_tx: watch::Sender<OnlinePeers>,
    mock_time_handle: MockTimeHandle,
    time_source: TimeSource,
    kura: Arc<Kura>,
    state: Arc<State>,
    chain_id: ChainId,
    account_id: AccountId,
    account_keypair: KeyPair,
    leader_private_key: PrivateKey,
    topology: Topology,
}

#[test]
fn lane_manifest_readiness_exposed() {
    let (metrics, telemetry) = test_state_telemetry(true);
    let lane_catalog = LaneCatalog::new(
        nonzero!(1_u32),
        vec![LaneConfig {
            id: LaneId::new(0),
            alias: "gov".to_string(),
            governance: Some("parliament".to_string()),
            ..LaneConfig::default()
        }],
    )
    .expect("lane catalog");
    telemetry.set_nexus_catalogs(&lane_catalog, &DataSpaceCatalog::default());

    let mut statuses = BTreeMap::new();
    statuses.insert(
        LaneId::new(0),
        LaneManifestStatus {
            lane: LaneId::new(0),
            alias: "gov".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: Some("parliament".to_string()),
            manifest_path: None,
            governance_rules: None,
            privacy_commitments: Vec::new(),
        },
    );
    telemetry.set_lane_manifest_registry(Arc::new(LaneManifestRegistry::from_statuses(statuses)));
    telemetry.record_lane_pipeline_summary(LaneId::new(0), LanePipelineSummary::default());
    let snapshot = metrics
        .nexus_scheduler_lane_teu_status
        .read()
        .expect("lane TEU cache")
        .get(&0)
        .cloned()
        .expect("lane snapshot");
    assert!(snapshot.manifest_required);
    assert!(!snapshot.manifest_ready);

    let mut ready_statuses = BTreeMap::new();
    ready_statuses.insert(
        LaneId::new(0),
        LaneManifestStatus {
            lane: LaneId::new(0),
            alias: "gov".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::FullReplica,
            governance: Some("parliament".to_string()),
            manifest_path: Some(PathBuf::from("/tmp/manifest.json")),
            governance_rules: Some(GovernanceRules::default()),
            privacy_commitments: Vec::new(),
        },
    );
    telemetry.set_lane_manifest_registry(Arc::new(LaneManifestRegistry::from_statuses(
        ready_statuses,
    )));
    telemetry.record_lane_pipeline_summary(LaneId::new(0), LanePipelineSummary::default());
    let updated = metrics
        .nexus_scheduler_lane_teu_status
        .read()
        .expect("lane TEU cache")
        .get(&0)
        .cloned()
        .expect("lane snapshot");
    assert!(updated.manifest_required);
    assert!(updated.manifest_ready);
}

#[test]
fn lane_relay_emergency_override_metric_increments() {
    let (metrics, telemetry) = test_state_telemetry(true);
    let lane_id = LaneId::new(0);
    let dataspace_id = DataSpaceId::new(7);
    let lane_catalog = LaneCatalog::new(
        nonzero!(1_u32),
        vec![LaneConfig {
            id: lane_id,
            dataspace_id,
            alias: "alpha".to_string(),
            ..LaneConfig::default()
        }],
    )
    .expect("lane catalog");
    telemetry.set_nexus_catalogs(&lane_catalog, &DataSpaceCatalog::default());

    telemetry.record_lane_relay_emergency_override(lane_id, dataspace_id, "applied");

    let lane_label = lane_id.as_u32().to_string();
    let dataspace_label = dataspace_id.as_u64().to_string();
    assert_eq!(
        metrics
            .lane_relay_emergency_override_total
            .with_label_values(&[lane_label.as_str(), dataspace_label.as_str(), "applied",])
            .get(),
        1
    );
}

#[test]
fn lane_relay_emergency_override_metric_skips_when_disabled() {
    let (metrics, telemetry) = test_state_telemetry(false);
    let lane_id = LaneId::SINGLE;
    let dataspace_id = DataSpaceId::UNIVERSAL;

    telemetry.record_lane_relay_emergency_override(lane_id, dataspace_id, "missing");

    let lane_label = lane_id.as_u32().to_string();
    let dataspace_label = dataspace_id.as_u64().to_string();
    assert_eq!(
        metrics
            .lane_relay_emergency_override_total
            .with_label_values(&[lane_label.as_str(), dataspace_label.as_str(), "missing",])
            .get(),
        0
    );
}

#[test]
fn lane_relay_emergency_override_metric_skips_when_nexus_disabled() {
    let (metrics, telemetry) = test_state_telemetry(true);
    let lane_id = LaneId::SINGLE;
    let dataspace_id = DataSpaceId::UNIVERSAL;
    telemetry.set_nexus_enabled(false);

    telemetry.record_lane_relay_emergency_override(lane_id, dataspace_id, "missing");

    let lane_label = lane_id.as_u32().to_string();
    let dataspace_label = dataspace_id.as_u64().to_string();
    assert_eq!(
        metrics
            .lane_relay_emergency_override_total
            .with_label_values(&[lane_label.as_str(), dataspace_label.as_str(), "missing",])
            .get(),
        0
    );
}

#[test]
fn nexus_disable_clears_dataspace_teu_status_cache() {
    let (metrics, telemetry) = test_state_telemetry(true);
    let lane_id = LaneId::SINGLE;
    let dataspace_id = DataSpaceId::new(7);

    telemetry.record_nexus_scheduler_dataspace_teu(
        lane_id,
        dataspace_id,
        DataspaceTeuGaugeUpdate {
            backlog: 12,
            age_slots: 3,
            virtual_finish: 9,
        },
    );

    let key = (lane_id.as_u32(), dataspace_id.as_u64());
    assert!(
        metrics
            .nexus_scheduler_dataspace_teu_status
            .read()
            .expect("dataspace TEU status cache lock poisoned")
            .contains_key(&key)
    );

    telemetry.set_nexus_enabled(false);

    assert!(
        metrics
            .nexus_scheduler_dataspace_teu_status
            .read()
            .expect("dataspace TEU status cache lock poisoned")
            .is_empty()
    );
}

#[test]
fn amx_metrics_recorded() {
    let (metrics, telemetry) = test_state_telemetry(true);
    let lane_catalog = LaneCatalog::new(
        nonzero!(8_u32),
        vec![LaneConfig {
            id: LaneId::new(7),
            alias: "exec".to_string(),
            ..LaneConfig::default()
        }],
    )
    .expect("lane catalog");
    telemetry.set_nexus_catalogs(&lane_catalog, &DataSpaceCatalog::default());

    let lane = LaneId::new(7);
    telemetry.observe_amx_prepare_ms(lane, 12.0);
    telemetry.observe_amx_commit_ms(lane, 4.0);
    telemetry.observe_ivm_exec_ms(lane, 9.0);
    telemetry.inc_amx_abort(lane, "prepare");

    assert_eq!(
        metrics
            .amx_prepare_ms
            .with_label_values(&["7"])
            .get_sample_count(),
        1
    );
    assert_eq!(
        metrics
            .amx_commit_ms
            .with_label_values(&["7"])
            .get_sample_count(),
        1
    );
    assert_eq!(
        metrics
            .ivm_exec_ms
            .with_label_values(&["7"])
            .get_sample_count(),
        1
    );
    assert_eq!(
        metrics
            .amx_abort_total
            .with_label_values(&["7", "prepare"])
            .get(),
        1
    );
}

#[cfg(feature = "telemetry")]
#[test]
fn quantity_nano_projection_is_deterministic_and_saturating() {
    let exact = Quantity::from_canonical_numeric(Numeric::new(42_u32, 9))
        .expect("nano-exact fixture is a quantity");
    assert_eq!(quantity_to_nano_saturating(&exact), 42);

    let sub_nano = Quantity::from_canonical_numeric(Numeric::new(19_u32, 10))
        .expect("sub-nano fixture is a quantity");
    assert_eq!(quantity_to_nano_saturating(&sub_nano), 1);

    assert_eq!(
        quantity_to_nano_saturating(&Quantity::from(u128::MAX)),
        u128::MAX
    );
}

#[cfg(feature = "telemetry")]
#[test]
fn sorafs_proof_health_metrics_recorded() {
    let (metrics, telemetry) = test_state_telemetry(true);
    let provider_id = ProviderId::new([0x11; 32]);
    let alert = SorafsProofHealthAlert {
        provider_id,
        window_start_epoch: 1,
        window_end_epoch: 2,
        prior_strikes: 0,
        strike_threshold: 1,
        pdp_challenges: 4,
        pdp_failures: 3,
        potr_windows: 2,
        potr_breaches: 1,
        triggered_by_pdp: true,
        triggered_by_potr: false,
        max_pdp_failures: 0,
        max_potr_breaches: 0,
        penalty_bond_bps: 100,
        penalty_applied: Quantity::from_canonical_numeric(Numeric::new(42_u32, 9))
            .expect("nano-XOR penalty fixture is a valid quantity"),
        cooldown_active: false,
    };
    telemetry.record_sorafs_proof_health_alert(&alert);
    let provider_hex = hex::encode(provider_id.as_bytes());
    assert_eq!(
        metrics
            .torii_sorafs_proof_health_alerts_total
            .with_label_values(&[provider_hex.as_str(), "pdp", "penalty_applied"])
            .get(),
        1
    );
    assert_eq!(
        metrics
            .torii_sorafs_proof_health_pdp_failures
            .with_label_values(&[provider_hex.as_str()])
            .get(),
        i64::from(alert.pdp_failures)
    );
    assert_eq!(
        metrics
            .torii_sorafs_proof_health_potr_breaches
            .with_label_values(&[provider_hex.as_str()])
            .get(),
        i64::from(alert.potr_breaches)
    );
    let penalty_nano = u64::try_from(
        quantity_to_nano_saturating(&alert.penalty_applied).min(u128::from(u64::MAX)),
    )
    .expect("clamped");
    assert_eq!(
        metrics
            .torii_sorafs_proof_health_penalty_nano
            .with_label_values(&[provider_hex.as_str()])
            .get(),
        penalty_nano
    );
    assert_eq!(
        metrics
            .torii_sorafs_proof_health_window_end_epoch
            .with_label_values(&[provider_hex.as_str()])
            .get(),
        alert.window_end_epoch
    );
    assert_eq!(
        metrics
            .torii_sorafs_proof_health_cooldown
            .with_label_values(&[provider_hex.as_str()])
            .get(),
        0
    );
}

#[cfg(feature = "telemetry")]
#[test]
#[allow(clippy::too_many_lines)]
fn confidential_tree_metrics_recorded() {
    let (metrics, telemetry) = test_state_telemetry(true);
    let asset_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("sora", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let label = asset_id.to_string();

    let initial = ConfidentialTreeStats {
        commitments: 42,
        tree_depth: 17,
        root_history: 8,
        frontier_checkpoints: 3,
        last_checkpoint_height: 24,
        last_checkpoint_commitments: 21,
        root_evictions: 0,
        frontier_evictions: 0,
    };

    telemetry.record_confidential_tree_stats(&asset_id, initial);

    assert_eq!(
        metrics
            .confidential_tree_commitments
            .with_label_values(&[label.as_str()])
            .get(),
        initial.commitments
    );
    assert_eq!(
        metrics
            .confidential_tree_depth
            .with_label_values(&[label.as_str()])
            .get(),
        initial.tree_depth
    );
    assert_eq!(
        metrics
            .confidential_root_history_entries
            .with_label_values(&[label.as_str()])
            .get(),
        initial.root_history
    );
    assert_eq!(
        metrics
            .confidential_frontier_checkpoints
            .with_label_values(&[label.as_str()])
            .get(),
        initial.frontier_checkpoints
    );
    assert_eq!(
        metrics
            .confidential_frontier_last_height
            .with_label_values(&[label.as_str()])
            .get(),
        initial.last_checkpoint_height
    );
    assert_eq!(
        metrics
            .confidential_frontier_last_commitments
            .with_label_values(&[label.as_str()])
            .get(),
        initial.last_checkpoint_commitments
    );
    assert_eq!(
        metrics
            .confidential_root_evictions_total
            .with_label_values(&[label.as_str()])
            .get(),
        0
    );
    assert_eq!(
        metrics
            .confidential_frontier_evictions_total
            .with_label_values(&[label.as_str()])
            .get(),
        0
    );

    let updated = ConfidentialTreeStats {
        commitments: 64,
        tree_depth: 19,
        root_history: 10,
        frontier_checkpoints: 4,
        last_checkpoint_height: 48,
        last_checkpoint_commitments: 34,
        root_evictions: 2,
        frontier_evictions: 1,
    };

    telemetry.record_confidential_tree_stats(&asset_id, updated);

    assert_eq!(
        metrics
            .confidential_tree_commitments
            .with_label_values(&[label.as_str()])
            .get(),
        updated.commitments
    );
    assert_eq!(
        metrics
            .confidential_tree_depth
            .with_label_values(&[label.as_str()])
            .get(),
        updated.tree_depth
    );
    assert_eq!(
        metrics
            .confidential_root_history_entries
            .with_label_values(&[label.as_str()])
            .get(),
        updated.root_history
    );
    assert_eq!(
        metrics
            .confidential_frontier_checkpoints
            .with_label_values(&[label.as_str()])
            .get(),
        updated.frontier_checkpoints
    );
    assert_eq!(
        metrics
            .confidential_frontier_last_height
            .with_label_values(&[label.as_str()])
            .get(),
        updated.last_checkpoint_height
    );
    assert_eq!(
        metrics
            .confidential_frontier_last_commitments
            .with_label_values(&[label.as_str()])
            .get(),
        updated.last_checkpoint_commitments
    );
    assert_eq!(
        metrics
            .confidential_root_evictions_total
            .with_label_values(&[label.as_str()])
            .get(),
        updated.root_evictions
    );
    assert_eq!(
        metrics
            .confidential_frontier_evictions_total
            .with_label_values(&[label.as_str()])
            .get(),
        updated.frontier_evictions
    );
}

#[cfg(feature = "telemetry")]
#[test]
fn confidential_tree_metrics_skip_when_disabled() {
    let (metrics, telemetry) = test_state_telemetry(false);
    let asset_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("sora", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let label = asset_id.to_string();
    let stats = ConfidentialTreeStats {
        commitments: 5,
        tree_depth: 6,
        root_history: 2,
        frontier_checkpoints: 1,
        last_checkpoint_height: 11,
        last_checkpoint_commitments: 7,
        root_evictions: 3,
        frontier_evictions: 4,
    };

    telemetry.record_confidential_tree_stats(&asset_id, stats);

    assert_eq!(
        metrics
            .confidential_tree_commitments
            .with_label_values(&[label.as_str()])
            .get(),
        0
    );
    assert_eq!(
        metrics
            .confidential_root_evictions_total
            .with_label_values(&[label.as_str()])
            .get(),
        0
    );
    assert_eq!(
        metrics
            .confidential_frontier_evictions_total
            .with_label_values(&[label.as_str()])
            .get(),
        0
    );
    assert_eq!(
        metrics
            .confidential_frontier_last_height
            .with_label_values(&[label.as_str()])
            .get(),
        0
    );
    assert_eq!(
        metrics
            .confidential_frontier_last_commitments
            .with_label_values(&[label.as_str()])
            .get(),
        0
    );
}

#[cfg(feature = "telemetry")]
#[test]
fn confidential_gas_schedule_metrics_update() {
    let metrics = Metrics::default();
    let gas = ActualConfidentialGas {
        proof_base: 7,
        per_public_input: 11,
        per_proof_byte: 13,
        per_nullifier: 17,
        per_commitment: 19,
    };

    metrics.set_confidential_gas_schedule(&gas);

    assert_eq!(metrics.confidential_gas_base_verify.get(), gas.proof_base);
    assert_eq!(
        metrics.confidential_gas_per_public_input.get(),
        gas.per_public_input
    );
    assert_eq!(
        metrics.confidential_gas_per_proof_byte.get(),
        gas.per_proof_byte
    );
    assert_eq!(
        metrics.confidential_gas_per_nullifier.get(),
        gas.per_nullifier
    );
    assert_eq!(
        metrics.confidential_gas_per_commitment.get(),
        gas.per_commitment
    );
}

#[cfg(feature = "telemetry")]
#[test]
fn confidential_gas_usage_metrics_update() {
    let (metrics, telemetry) = test_state_telemetry(true);
    telemetry.set_confidential_gas_usage(42, 84);
    assert_eq!(metrics.confidential_gas_tx_used.get(), 42);
    assert_eq!(metrics.confidential_gas_block_used.get(), 84);
    assert_eq!(metrics.confidential_gas_total.get(), 42);
}

#[cfg(feature = "telemetry")]
#[test]
fn block_fee_units_reset_clears_gauge() {
    let (metrics, telemetry) = test_state_telemetry(true);
    telemetry.add_block_fee_amount(
        &"0.042"
            .parse::<Quantity>()
            .expect("canonical block fee quantity"),
    );
    assert_eq!(metrics.block_fee_total_units.get(), 42);
    assert_eq!(metrics.block_fee_total_scale.get(), 3);
    telemetry.reset_block_fee_units();
    assert_eq!(metrics.block_fee_total_units.get(), 0);
    assert_eq!(metrics.block_fee_total_scale.get(), 0);
}

#[test]
fn space_directory_metrics_cover_lifecycle() {
    let (metrics, telemetry) = test_state_telemetry(true);
    let dataspace = DataSpaceId::new(11);
    let dataspace_catalog = DataSpaceCatalog::new(vec![DataSpaceMetadata {
        id: dataspace,
        alias: "cbdc".to_string(),
        description: Some("CBDC lane profile".to_string()),
        fault_tolerance: 1,
    }])
    .expect("dataspace catalog");
    telemetry.set_nexus_catalogs(&LaneCatalog::default(), &dataspace_catalog);

    let uaid = UniversalAccountId::from_hash(Hash::new(b"uaid::telemetry"));
    let manifest = AssetPermissionManifest {
        version: ManifestVersion::default(),
        uaid,
        dataspace,
        issued_ms: 1,
        activation_epoch: 5,
        expiry_epoch: None,
        entries: Vec::new(),
    };
    let mut record = SpaceDirectoryManifestRecord::new(manifest);
    record.lifecycle.mark_activated(5);
    let mut manifest_set = SpaceDirectoryManifestSet::default();
    manifest_set.upsert(record);

    let mut world = World::default();
    {
        let storage = world.space_directory_manifests_mut_for_testing();
        storage.insert(uaid, manifest_set);
    }
    let manifest_view = world.space_directory_manifests.view();
    telemetry.seed_space_directory_manifests(&manifest_view);

    assert_eq!(
        metrics
            .nexus_space_directory_active_manifests
            .with_label_values(&["cbdc", "11", "CBDC lane profile"])
            .get(),
        1
    );

    let revoked = SpaceDirectoryEvent::ManifestRevoked(SpaceDirectoryManifestRevoked {
        dataspace,
        uaid,
        manifest_hash: Hash::new(b"manifest-hash"),
        revoked_epoch: 9,
        reason: Some("fraud".to_string()),
    });
    telemetry.on_space_directory_event(&revoked);

    assert_eq!(
        metrics
            .nexus_space_directory_active_manifests
            .with_label_values(&["cbdc", "11", "CBDC lane profile"])
            .get(),
        0
    );
    assert_eq!(
        metrics
            .nexus_space_directory_revocations_total
            .with_label_values(&["cbdc", "11", "fraud"])
            .get(),
        1
    );

    telemetry.record_space_directory_revision(dataspace);
    assert_eq!(
        metrics
            .nexus_space_directory_revision_total
            .with_label_values(&["cbdc", "11"])
            .get(),
        1
    );
}

#[test]
fn lane_headroom_pct_computes_expected_ratio() {
    let low = LaneTeuGaugeUpdate {
        capacity: 1_000,
        committed: 950,
        buckets: NexusLaneTeuBuckets {
            floor: 600,
            headroom: 50,
            must_serve: 300,
            circuit_breaker: 0,
        },
        trigger_level: 0,
        starvation_bound_slots: 16,
    };
    assert_eq!(StateTelemetry::lane_headroom_pct(&low), 5);

    let zero_capacity = LaneTeuGaugeUpdate {
        capacity: 0,
        committed: 0,
        buckets: NexusLaneTeuBuckets::default(),
        trigger_level: 0,
        starvation_bound_slots: 0,
    };
    assert_eq!(StateTelemetry::lane_headroom_pct(&zero_capacity), 100);
}

#[test]
fn lane_headroom_event_emits_expected_fields() {
    let (metrics, telemetry) = test_state_telemetry(true);
    let mut snapshot = NexusLaneTeuStatus::default();
    snapshot.deferrals.cap_exceeded = 3;
    snapshot.must_serve_truncations = 1;
    let update = LaneTeuGaugeUpdate {
        capacity: 1_000,
        committed: 950,
        buckets: NexusLaneTeuBuckets {
            floor: 600,
            headroom: 50,
            must_serve: 300,
            circuit_breaker: 50,
        },
        trigger_level: 0,
        starvation_bound_slots: 24,
    };

    let payload = telemetry
        .emit_lane_headroom_event(LaneId::new(2), &snapshot, &update, 5)
        .expect("headroom payload");
    let json = norito::json::to_string(&payload).expect("serialize headroom payload");
    assert!(json.contains("\"lane_id\":2"));
    assert!(json.contains("\"headroom_pct\":5"));
    assert!(json.contains("\"cap_exceeded\":3"));
}

#[test]
fn lane_headroom_event_triggers_below_threshold() {
    let low = LaneTeuGaugeUpdate {
        capacity: 1_000,
        committed: 950,
        buckets: NexusLaneTeuBuckets {
            floor: 600,
            headroom: 50,
            must_serve: 300,
            circuit_breaker: 50,
        },
        trigger_level: 0,
        starvation_bound_slots: 24,
    };
    let high = LaneTeuGaugeUpdate {
        capacity: 1_000,
        committed: 800,
        buckets: NexusLaneTeuBuckets {
            floor: 600,
            headroom: 200,
            must_serve: 200,
            circuit_breaker: 0,
        },
        trigger_level: 0,
        starvation_bound_slots: 24,
    };
    let low_pct = StateTelemetry::lane_headroom_pct(&low);
    let high_pct = StateTelemetry::lane_headroom_pct(&high);
    assert!(StateTelemetry::should_emit_lane_headroom_event(
        low_pct, &low
    ));
    assert!(!StateTelemetry::should_emit_lane_headroom_event(
        high_pct, &high
    ));
}

#[cfg(feature = "telemetry")]
#[test]
fn social_escrow_gauge_and_rejections_recorded() {
    let (metrics, telemetry) = test_state_telemetry(true);
    let binding = KeyedHash::new(
        "pepper-social-test",
        b"pepper-social-test",
        b"handle-social",
    );
    let (sender, _sender_keypair) = gen_account_in("wonderland");
    let escrow = ViralEscrowRecord {
        binding_hash: binding.clone(),
        sender,
        amount: Quantity::from(5_u32),
        created_at_ms: 10,
    };

    telemetry.on_social_event(&SocialEvent::EscrowCreated(ViralEscrowCreated {
        escrow: escrow.clone(),
    }));
    assert_eq!(metrics.social_open_escrows.get(), 1);

    telemetry.on_social_event(&SocialEvent::EscrowCancelled(ViralEscrowCancelled {
        escrow,
        cancelled_at_ms: 20,
    }));
    assert_eq!(metrics.social_open_escrows.get(), 0);

    record_social_rejection(&telemetry, "duplicate_escrow");
    assert_eq!(
        metrics
            .social_rejections_total
            .with_label_values(&["duplicate_escrow"])
            .get(),
        1
    );
}

#[test]
fn oracle_metrics_recorded() {
    use iroha_crypto::Hash;
    use iroha_primitives::numeric::Numeric;
    let (metrics, telemetry) = test_state_telemetry(true);
    telemetry.observe_oracle_settlement_context(
        &"12.5".parse::<Numeric>().expect("canonical TWAP"),
        75,
        150,
        4_500,
    );

    assert_eq!(metrics.oracle_twap_window_seconds.get(), 75);
    assert_eq!(metrics.oracle_haircut_basis_points.get(), 150);
    assert!((metrics.oracle_price_local_per_xor.get() - 12.5).abs() < f64::EPSILON);
    assert!(
        (metrics.oracle_staleness_seconds.get() - 4.5).abs() < f64::EPSILON,
        "expected 4.5s staleness"
    );

    let feed_id: iroha_data_model::oracle::FeedId =
        "price_xor_usd".parse().expect("feed id parses");
    let evidence_hashes = vec![Hash::new(b"evidence-1"), Hash::new(b"evidence-2")];
    telemetry.observe_oracle_aggregation(&feed_id, 3, &evidence_hashes, Duration::from_millis(12));
    let observations = metrics
        .oracle_observations_total
        .get_metric_with_label_values(&[feed_id.as_str()])
        .expect("counter present")
        .get();
    assert_eq!(observations, 3);
    let feed_events = metrics
        .oracle_feed_events_total
        .get_metric_with_label_values(&[feed_id.as_str()])
        .expect("counter present")
        .get();
    assert_eq!(feed_events, 1);
    let with_evidence = metrics
        .oracle_feed_events_with_evidence_total
        .get_metric_with_label_values(&[feed_id.as_str()])
        .expect("counter present")
        .get();
    assert_eq!(with_evidence, 1);
    let evidence_hashes_total = metrics
        .oracle_evidence_hashes_total
        .get_metric_with_label_values(&[feed_id.as_str()])
        .expect("counter present")
        .get();
    assert_eq!(evidence_hashes_total, 2);
    let histogram = metrics
        .oracle_aggregation_duration_ms
        .get_metric_with_label_values(&[feed_id.as_str()])
        .expect("histogram present");
    assert_eq!(histogram.get_sample_count(), 1);
    assert!(
        histogram.get_sample_sum() >= 12.0,
        "histogram sum should record latency"
    );
}

#[test]
#[cfg(feature = "telemetry")]
fn sorafs_node_micropayment_sink_updates_telemetry_store() {
    let metrics = Arc::new(Metrics::default());
    super::global_sorafs_node_otel().set_micropayment_sink(None);
    let telemetry = Telemetry::new(metrics, true);

    let provider = "feedcafe";
    let credits = MicropaymentCreditSnapshot {
        deterministic_charge: 42_u64.into(),
        credit_generated: 21_u64.into(),
        credit_applied: 11_u64.into(),
        credit_carry: 10_u64.into(),
        outstanding: 1_u64.into(),
    };
    let tickets = MicropaymentTicketCounters {
        processed: 5,
        won: 2,
        duplicate: 1,
    };

    super::global_sorafs_node_otel().record_micropayment_sample(provider, credits.clone(), tickets);

    let stored = telemetry
        .micropayment_sample(provider)
        .expect("micropayment sample recorded");
    assert_eq!(stored.credits, credits);
    assert_eq!(stored.tickets, tickets);

    super::global_sorafs_node_otel().set_micropayment_sink(None);
}
