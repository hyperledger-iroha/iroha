//! Deterministic observations for the in-process demonstration, with one
//! simulated ledger clock for every endpoint and distinct peer timings.

use std::time::Duration;

use iroha_data_model::block::consensus::PERMISSIONED_TAG;
use iroha_torii_shared::status::{
    NexusDataspaceCatalogStatus, NexusDataspaceTeuStatus, NexusLaneTeuBuckets, NexusLaneTeuStatus,
    SumeragiConsensusStatus, Uptime,
};

use super::{MetricsSnapshot, PeerSnapshot, StatusPayload};

/// Sample the same eight transactions every two seconds on all replicas.
/// The peer index is one-based, matching the generated stub endpoints.
pub(crate) fn stub_snapshot(
    peer_index: usize,
    total_peers: usize,
    elapsed: Duration,
) -> PeerSnapshot {
    const START_MS: u64 = 1_700_000_000_000;
    let millis = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    let observed_at_ms = START_MS.saturating_add(millis);
    let blocks = 43 + millis / 2_000;
    let age = millis % 2_000;
    let queue_size = age / 250 + 1;
    let committed_at = observed_at_ms - age;
    let timing = (peer_index as u64) % 31;
    let mut status = StatusPayload {
        observed_at_ms,
        peers: total_peers.saturating_sub(1) as u64,
        blocks,
        blocks_non_empty: blocks,
        commit_time_ms: 85 + blocks % 13 + timing,
        txs_approved: blocks * 8,
        uptime: Uptime(Duration::from_secs(86).saturating_add(elapsed)),
        queue_size,
        queue_queued: queue_size,
        last_block_committed_at_ms: committed_at,
        last_non_empty_block_committed_at_ms: committed_at,
        time_since_last_block_ms: age,
        time_since_last_non_empty_block_ms: age,
        sumeragi: Some(SumeragiConsensusStatus {
            mode_tag: PERMISSIONED_TAG.to_owned(),
            tx_queue_depth: queue_size,
            tx_queue_capacity: 1024,
            tx_queue_retained_bytes: queue_size * 512,
            tx_queue_max_retained_bytes: 1024 * 512,
            tx_queue_oldest_queued_age_ms: age,
            ..SumeragiConsensusStatus::default()
        }),
        ..StatusPayload::default()
    };
    env!("CARGO_PKG_VERSION").clone_into(&mut status.build.version);
    // This small demo catalog happens to route each data space through one lane.
    // All three status collections reference the same explicit pair of IDs.
    for (dataspace_id, alias, lane_id, lane_alias, backlog) in [
        (0, "universal", 0, "core", queue_size.div_ceil(2)),
        (1, "payments", 1, "payments", queue_size / 2),
    ] {
        let entry = NexusDataspaceCatalogStatus {
            dataspace_id,
            alias: alias.to_owned(),
            lane_id,
            lane_alias: lane_alias.to_owned(),
            visibility: "public".to_owned(),
            storage_profile: "full".to_owned(),
            manifest_ready: true,
            ..NexusDataspaceCatalogStatus::default()
        };
        status.teu_lane_commit.push(NexusLaneTeuStatus {
            dataspace_id,
            dataspace_alias: Some(entry.alias.clone()),
            lane_id,
            alias: entry.lane_alias.clone(),
            visibility: Some(entry.visibility.clone()),
            storage_profile: entry.storage_profile.clone(),
            manifest_ready: entry.manifest_ready,
            block_height: blocks,
            capacity: 16,
            committed: 4,
            buckets: NexusLaneTeuBuckets {
                floor: 4,
                ..NexusLaneTeuBuckets::default()
            },
            scheduler_utilization_pct: 25,
            tx_vertices: 4,
            ..NexusLaneTeuStatus::default()
        });
        status.teu_dataspace_backlog.push(NexusDataspaceTeuStatus {
            dataspace_id,
            alias: entry.alias.clone(),
            lane_id,
            fault_tolerance: 1,
            tx_served: blocks * 4,
            backlog,
            ..NexusDataspaceTeuStatus::default()
        });
        status.dataspace_catalog.push(entry);
    }
    PeerSnapshot {
        details: crate::consensus::demo(peer_index, total_peers, &status),
        status: Some(status),
        metrics: MetricsSnapshot {
            gas_used: Some(100 + blocks % 7 * 17),
            fee_units: Some(42 + blocks % 7),
            fee_scale: Some(3),
        },
        latency: Some(Duration::from_millis(4 + timing)),
        notices: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_peers_progress_together_and_roundtrip_as_torii_status() {
        let first = stub_snapshot(1, 4, Duration::from_millis(1_500));
        let replica = stub_snapshot(2, 4, Duration::from_millis(1_500));
        assert_eq!(first.metrics, replica.metrics);
        assert_ne!(first.latency, replica.latency);
        let status = first.status.unwrap();
        let other = replica.status.unwrap();
        assert_eq!(status.blocks, other.blocks);
        assert_eq!(status.txs_approved, other.txs_approved);
        assert_eq!(status.observed_at_ms, other.observed_at_ms);
        let encoded = norito::json::to_json(&status).unwrap();
        let decoded: StatusPayload = norito::json::from_json(&encoded).unwrap();
        assert_eq!(decoded.build.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(decoded.uptime.0, Duration::from_millis(87_500));
        assert_eq!(decoded.sumeragi.unwrap().tx_queue_depth, decoded.queue_size);
        assert_eq!(decoded.dataspace_catalog.len(), 2);
        assert_eq!(
            decoded
                .teu_dataspace_backlog
                .iter()
                .map(|d| d.backlog)
                .sum::<u64>(),
            decoded.queue_size
        );
        assert_eq!(
            decoded
                .teu_dataspace_backlog
                .iter()
                .map(|d| d.tx_served)
                .sum::<u64>(),
            decoded.txs_approved
        );
        let next = stub_snapshot(1, 4, Duration::from_millis(2_100));
        assert_ne!(first.metrics, next.metrics);
        let next = next.status.unwrap();
        assert_eq!(next.blocks, status.blocks + 1);
        assert_eq!(next.txs_approved, status.txs_approved + 8);
        assert!(next.observed_at_ms > status.observed_at_ms);
        assert_eq!(next.observed_at_ms - next.last_block_committed_at_ms, 100);
    }
}
