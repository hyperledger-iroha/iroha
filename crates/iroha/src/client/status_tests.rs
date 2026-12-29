//! Tests for the `client` module's status tests surface.

use iroha_telemetry::metrics::{
    BuildStatus, CryptoStatus, GovernanceStatus, Halo2Status, StackStatus, SumeragiConsensusStatus,
};
use norito::json::Value as JsonValue;

use super::*;

#[test]
fn decode_status_prefers_norito_bare() {
    let s = Status {
        build: BuildStatus::default(),
        observed_at_ms: 0,
        peers: 1,
        blocks: 2,
        blocks_non_empty: 1,
        commit_time_ms: 10,
        txs_approved: 3,
        txs_rejected: 1,
        last_rejection_at_ms: Some(50),
        txs_rejected_recent_5m: 1,
        uptime: Uptime(Duration::from_millis(1234)),
        view_changes: 0,
        queue_size: 7,
        queue_queued: 0,
        queue_inflight: 0,
        last_block_committed_at_ms: 0,
        last_non_empty_block_committed_at_ms: 0,
        time_since_last_block_ms: 0,
        time_since_last_non_empty_block_ms: 0,
        da_reschedule_total: 0,
        tx_gossip: TxGossipSnapshot::default(),
        stack: StackStatus::default(),
        crypto: CryptoStatus {
            sm_helpers_available: true,
            sm_openssl_preview_enabled: true,
            halo2: Halo2Status::default(),
        },
        offline: None,
        sumeragi: Some(SumeragiConsensusStatus::default()),
        governance: GovernanceStatus::default(),
        teu_lane_commit: Vec::new(),
        teu_dataspace_backlog: Vec::new(),
        dataspace_catalog: Vec::new(),
        nexus: None,
        sorafs_micropayments: Vec::new(),
        taikai_ingest: Vec::new(),
        taikai_alias_rotations: Vec::new(),
        da_receipt_cursors: Vec::new(),
    };
    let body = norito::to_bytes(&s).expect("encode status");
    let resp = mk_response(StatusCode::OK, body, Some("application/x-norito"));
    let got = decode_status_response(&resp).expect("decode");
    assert_eq!(got.peers, s.peers);
    assert_eq!(got.blocks, s.blocks);
    assert_eq!(got.blocks_non_empty, s.blocks_non_empty);
    assert_eq!(got.commit_time_ms, s.commit_time_ms);
    assert_eq!(got.txs_approved, s.txs_approved);
    assert_eq!(got.txs_rejected, s.txs_rejected);
    assert_eq!(got.view_changes, s.view_changes);
    assert_eq!(got.queue_size, s.queue_size);
    assert_eq!(got.uptime.0, s.uptime.0);
}

#[test]
fn decode_status_falls_back_to_json() {
    let s = Status {
        build: BuildStatus::default(),
        observed_at_ms: 0,
        peers: 5,
        blocks: 6,
        blocks_non_empty: 4,
        commit_time_ms: 200,
        txs_approved: 10,
        txs_rejected: 2,
        last_rejection_at_ms: Some(75),
        txs_rejected_recent_5m: 2,
        uptime: Uptime(Duration::from_millis(5678)),
        view_changes: 1,
        queue_size: 9,
        queue_queued: 0,
        queue_inflight: 0,
        last_block_committed_at_ms: 0,
        last_non_empty_block_committed_at_ms: 0,
        time_since_last_block_ms: 0,
        time_since_last_non_empty_block_ms: 0,
        da_reschedule_total: 0,
        tx_gossip: TxGossipSnapshot::default(),
        stack: StackStatus::default(),
        crypto: CryptoStatus {
            sm_helpers_available: false,
            sm_openssl_preview_enabled: false,
            halo2: Halo2Status::default(),
        },
        offline: None,
        sumeragi: Some(SumeragiConsensusStatus::default()),
        governance: GovernanceStatus::default(),
        teu_lane_commit: Vec::new(),
        teu_dataspace_backlog: Vec::new(),
        dataspace_catalog: Vec::new(),
        nexus: None,
        sorafs_micropayments: Vec::new(),
        taikai_ingest: Vec::new(),
        taikai_alias_rotations: Vec::new(),
        da_receipt_cursors: Vec::new(),
    };
    let body = norito::json::to_vec(&s).unwrap();
    let resp = mk_response(StatusCode::OK, body, Some("application/json"));
    let got = decode_status_response(&resp).expect("json decode");
    assert_eq!(got.blocks, s.blocks);
    assert_eq!(got.queue_size, s.queue_size);
}

#[test]
fn decode_status_json_defaults_missing_build_metadata() {
    let mut value = norito::json::to_value(&Status {
        build: BuildStatus::default(),
        observed_at_ms: 0,
        peers: 2,
        blocks: 3,
        blocks_non_empty: 2,
        commit_time_ms: 40,
        txs_approved: 8,
        txs_rejected: 0,
        last_rejection_at_ms: None,
        txs_rejected_recent_5m: 0,
        uptime: Uptime(Duration::from_millis(999)),
        view_changes: 0,
        queue_size: 1,
        queue_queued: 0,
        queue_inflight: 0,
        last_block_committed_at_ms: 0,
        last_non_empty_block_committed_at_ms: 0,
        time_since_last_block_ms: 0,
        time_since_last_non_empty_block_ms: 0,
        da_reschedule_total: 0,
        tx_gossip: TxGossipSnapshot::default(),
        stack: StackStatus::default(),
        crypto: CryptoStatus {
            sm_helpers_available: false,
            sm_openssl_preview_enabled: false,
            halo2: Halo2Status::default(),
        },
        offline: None,
        sumeragi: Some(SumeragiConsensusStatus::default()),
        governance: GovernanceStatus::default(),
        teu_lane_commit: Vec::new(),
        teu_dataspace_backlog: Vec::new(),
        dataspace_catalog: Vec::new(),
        nexus: None,
        sorafs_micropayments: Vec::new(),
        taikai_ingest: Vec::new(),
        taikai_alias_rotations: Vec::new(),
        da_receipt_cursors: Vec::new(),
    })
    .expect("encode status to json value");
    let JsonValue::Object(ref mut map) = value else {
        panic!("status should serialize as a JSON object");
    };
    map.remove("build");

    let body = norito::json::to_vec(&value).expect("encode modified json");
    let resp = mk_response(StatusCode::OK, body, Some("application/json"));
    let got = decode_status_response(&resp).expect("json decode");

    assert_eq!(got.build.git_commit_sha, "");
    assert_eq!(got.peers, 2);
    assert_eq!(got.blocks, 3);
    assert_eq!(got.queue_size, 1);
}

#[test]
fn lane_lifecycle_status_decodes_json_and_norito() {
    let status = lifecycle_status(true);
    let json = norito::json::to_vec(&status).expect("encode lifecycle status JSON");
    let response = mk_response(StatusCode::OK, json, Some(APPLICATION_JSON));
    assert_eq!(
        Client::decode_lane_lifecycle_status_for_test(&response)
            .expect("decode lifecycle status JSON"),
        status
    );

    let bytes = norito::to_bytes(&status).expect("encode lifecycle status Norito");
    let response = mk_response(StatusCode::OK, bytes, Some(APPLICATION_NORITO));
    assert_eq!(
        Client::decode_lane_lifecycle_status_for_test(&response)
            .expect("decode lifecycle status Norito"),
        status
    );
}

#[test]
fn lane_lifecycle_status_rejects_forged_commitment_and_malformed_payload() {
    let mut status = lifecycle_status(true);
    status.catalog_hash = Hash::prehashed([0x71; Hash::LENGTH]);
    let body = norito::json::to_vec(&status).expect("encode forged lifecycle status");
    let response = mk_response(StatusCode::OK, body, Some(APPLICATION_JSON));
    let error = Client::decode_lane_lifecycle_status_for_test(&response)
        .expect_err("forged lifecycle commitment must fail closed");
    assert!(
        format!("{error:#}").contains("catalog hash mismatch"),
        "unexpected validation error: {error:#}"
    );

    let response = mk_response(
        StatusCode::OK,
        br#"{"version":1,"nexus_enabled":true}"#.to_vec(),
        Some(APPLICATION_JSON),
    );
    assert!(Client::decode_lane_lifecycle_status_for_test(&response).is_err());
}
