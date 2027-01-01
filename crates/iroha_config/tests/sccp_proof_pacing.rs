//! Validate the node-local pacing of fee-exempt SCCP proof checks (`[queue.sccp_proofs]`).

use iroha_config::parameters::{actual::Root as ActualConfig, defaults, user::Root as UserConfig};
use iroha_config_base::{read::ConfigReader, toml::TomlSource};
use std::path::PathBuf;

fn parse_actual_config(inline_toml: &str) -> Result<ActualConfig, String> {
    let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");
    let table: toml::Table = inline_toml.parse().expect("inline TOML should parse");
    let user = ConfigReader::new()
        .read_toml_with_extends(base_path)
        .expect("base config should load")
        .with_toml_source(TomlSource::inline(table))
        .read_and_complete::<UserConfig>()
        .map_err(|error| format!("{error:?}"))?;
    user.parse().map_err(|error| format!("{error:?}"))
}

#[test]
fn sccp_proof_pacing_has_a_working_default() {
    let pacing = parse_actual_config("")
        .expect("the default configuration parses")
        .queue
        .sccp_proofs;
    assert_eq!(
        pacing.tracked_sources,
        defaults::queue::SCCP_PROOF_TRACKED_SOURCES
    );
    assert_eq!(
        pacing.verification_rate_per_sec,
        defaults::queue::SCCP_PROOF_VERIFICATION_RATE_PER_SEC
    );
    assert_eq!(
        pacing.verification_burst,
        defaults::queue::SCCP_PROOF_VERIFICATION_BURST
    );
}

#[test]
fn sccp_proof_pacing_overrides_reach_the_actual_config() {
    let pacing = parse_actual_config(
        "[queue.sccp_proofs]\ntracked_sources = 7\nverification_rate_per_sec = 3\nverification_burst = 5\n",
    )
    .expect("nonzero pacing parses")
    .queue
    .sccp_proofs;
    assert_eq!(pacing.tracked_sources.get(), 7);
    assert_eq!(pacing.verification_rate_per_sec.get(), 3);
    assert_eq!(pacing.verification_burst.get(), 5);
}

#[test]
fn sccp_proof_pacing_refuses_zero() {
    for key in [
        "tracked_sources",
        "verification_rate_per_sec",
        "verification_burst",
    ] {
        let error = parse_actual_config(&format!("[queue.sccp_proofs]\n{key} = 0\n"))
            .expect_err("a zero bound is refused");
        assert!(error.contains(key), "{key}: {error}");
    }
}
