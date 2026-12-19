//! Soak tests for Norito columnar cache guards and telemetry.
use norito::{
    Error,
    columnar::{
        MAX_CACHE_ROWS, adaptive_metrics_snapshot, encode_opt_str_column, view_opt_str_column,
    },
};

// Both tests check exact rejection counts. Keep the deliberate rejection
// outside the successful soak's measurement window.
static CACHE_REJECTIONS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn cache_metrics_accumulate_over_soak() {
    let _guard = CACHE_REJECTIONS.lock().unwrap();
    let rows: Vec<Option<&str>> = vec![
        Some("alpha"),
        None,
        Some("beta"),
        Some("gamma"),
        Some("delta"),
    ];
    let (bytes, _present) = encode_opt_str_column(&rows);
    let before = adaptive_metrics_snapshot();
    for _ in 0..5 {
        let view = view_opt_str_column(&bytes, rows.len()).expect("view");
        assert_eq!(view.len(), rows.len());
        // Touch a few rows to ensure we exercise cached lookups.
        assert_eq!(view.get(0).expect("row").unwrap(), "alpha");
        assert!(view.get(1).expect("row").is_none());
    }
    let snap = adaptive_metrics_snapshot();
    let builds_delta = snap.cache_builds.saturating_sub(before.cache_builds);
    assert!(
        builds_delta >= 1,
        "expected the cache to build at least once during the soak (Δ={builds_delta})"
    );
    let rows_delta = snap
        .cache_rows_total
        .saturating_sub(before.cache_rows_total);
    assert!(
        rows_delta >= rows.len() as u64,
        "rows_total should record cached rows (Δ={rows_delta})"
    );
    assert_eq!(snap.cache_rejects, before.cache_rejects);
    assert_eq!(snap.cache_reject_rows_total, before.cache_reject_rows_total);
}
#[test]
fn cache_rejects_malicious_presence_stream() {
    let _guard = CACHE_REJECTIONS.lock().unwrap();
    let n_rows = MAX_CACHE_ROWS + 1;
    let bytes = vec![0u8; n_rows.div_ceil(8).next_multiple_of(4) + 4];
    let before = adaptive_metrics_snapshot();
    let err = match view_opt_str_column(&bytes, n_rows) {
        Ok(_) => panic!("rows limit should reject oversize payload"),
        Err(err) => err,
    };
    match err {
        Error::UnsupportedFeature(msg) => {
            assert!(msg.contains("cache"), "unexpected message: {msg}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
    let snap = adaptive_metrics_snapshot();
    assert_eq!(snap.cache_rejects, before.cache_rejects + 1);
    assert_eq!(
        snap.cache_reject_rows_total,
        before.cache_reject_rows_total + n_rows as u64
    );
}
