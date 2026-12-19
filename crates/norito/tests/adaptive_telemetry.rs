//! Sanity-check adaptive AoS/NCB telemetry under a controlled small-N sample.
use norito::columnar::{
    ADAPTIVE_TAG_AOS, ADAPTIVE_TAG_NCB, adaptive_metrics_snapshot, encode_ncb_u64_str_bool,
    encode_rows_u64_str_bool_adaptive,
};

#[test]
fn adaptive_two_pass_records_probe_and_bytes_saved() {
    let rows = [(1, "alpha", true), (2, "beta", false)];
    let aos_len = norito::aos::encode_rows_u64_str_bool(&rows).len();
    let ncb_len = encode_ncb_u64_str_bool(&rows).len();
    let diff = aos_len.abs_diff(ncb_len) as u64;

    // Other tests can add to these process-wide counters between snapshots.
    let before = adaptive_metrics_snapshot();
    let bytes = encode_rows_u64_str_bool_adaptive(&rows);
    let after = adaptive_metrics_snapshot();
    assert!(after.probes > before.probes);
    assert!(after.bytes_saved_total >= before.bytes_saved_total + diff);
    if ncb_len < aos_len {
        assert_eq!(bytes[0], ADAPTIVE_TAG_NCB);
        assert!(after.ncb_selected > before.ncb_selected);
    } else {
        assert_eq!(bytes[0], ADAPTIVE_TAG_AOS);
        assert!(after.aos_selected > before.aos_selected);
    }
}
