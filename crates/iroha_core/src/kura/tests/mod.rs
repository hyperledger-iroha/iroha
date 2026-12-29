//! Kura persistence test-suite hub.

// Textual includes preserve every test in the existing `kura::tests` namespace.
include!("01_support_snapshot_bootstrap_and_rewrite.rs");
include!("01a_retained_eviction_and_rewrite_tail.rs");
include!("02_replacement_and_preflight.rs");
include!("03_preflight_and_merge_entry.rs");
include!("03a_preflight_and_merge_entry_tail.rs");
include!("04_merge_log_and_associations.rs");
include!("05_merge_resolution_and_eviction.rs");
include!("05a_replica_advert_and_body_eviction.rs");
include!("06_eviction_and_autonomous_lanes.rs");
include!("07a_autonomous_reservation_reconciliation_support.rs");
include!("07_autonomous_lanes_and_sidecars.rs");
include!("07b_autonomous_reservation_reconciliation_tests.rs");
include!("08_lane_receipts_and_artifacts.rs");
include!("09_lane_artifacts_and_fastpq.rs");
include!("10_native_amx_and_roster.rs");
include!("10b_native_amx_prepublication_transition.rs");
include!("11_roster_and_progress_sidecars.rs");
include!("12_sidecar_index_and_pruning.rs");
include!("13_manifests_and_fsync.rs");
