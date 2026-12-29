use super::{Status, normalize_status_block_visibility};
use iroha_telemetry::metrics::SumeragiConsensusStatus;

fn sumeragi_status(commit_qc_height: u64) -> SumeragiConsensusStatus {
    let mut status = SumeragiConsensusStatus::default();
    status.commit_qc_height = commit_qc_height;
    status
}

#[test]
fn authoritative_state_height_replaces_lagging_and_leading_counters() {
    for telemetry_height in [3, 19] {
        let mut status = Status {
            blocks: telemetry_height,
            sumeragi: Some(sumeragi_status(telemetry_height)),
            ..Status::default()
        };
        normalize_status_block_visibility(&mut status, Some(11));
        assert_eq!(status.blocks, 11);
    }
}
#[test]
fn missing_state_anchor_keeps_monotonic_commit_qc_fallback() {
    let mut status = Status {
        blocks: 5,
        sumeragi: Some(sumeragi_status(8)),
        ..Status::default()
    };
    normalize_status_block_visibility(&mut status, None);
    assert_eq!(status.blocks, 8);
}
