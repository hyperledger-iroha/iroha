//! Aggregate integration target for the `xtask` command-line workflows.

use std::path::{Path, PathBuf};

fn workspace_parent() -> Option<&'static Path> {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent()
}

fn workspace_root() -> PathBuf {
    workspace_parent().unwrap().to_path_buf()
}

mod address_vectors;
mod android_dashboard_parity_cli;
mod codec_rans_tables;
mod da_proof_bench;
mod iso_bridge_lint;
mod ministry_agenda;
mod mochi_bundle;
mod sm_wycheproof_sync;
mod soradns_cli;
mod sorafs_fetch_fixture;
mod soranet_bug_bounty;
mod soranet_chaos;
mod soranet_gateway_billing;
mod soranet_pop_template;
mod streaming_bundle_check;
mod streaming_entropy_bench;
