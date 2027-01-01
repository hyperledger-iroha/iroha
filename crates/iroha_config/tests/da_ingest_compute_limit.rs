//! Validate DA ingestion compute concurrency and retained-source disk limits.

use iroha_config::parameters::{actual::Root as ActualConfig, defaults, user::Root as UserConfig};
use iroha_config_base::{read::ConfigReader, toml::TomlSource};
use std::path::PathBuf;
fn base_reader() -> ConfigReader {
    let base_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/base.toml");
    ConfigReader::new()
        .read_toml_with_extends(base_path)
        .expect("base config should load")
}
fn parse_actual_config(inline_toml: &str) -> Result<ActualConfig, String> {
    let table: toml::Table = inline_toml.parse().expect("inline TOML should parse");
    let user = base_reader()
        .with_toml_source(TomlSource::inline(table))
        .read_and_complete::<UserConfig>()
        .map_err(|error| format!("{error:?}"))?;
    user.parse().map_err(|error| format!("{error:?}"))
}
#[test]
fn da_ingest_compute_limit_has_a_nonzero_production_default() {
    let config = parse_actual_config("").expect("default DA ingest config should parse");
    assert_eq!(
        config.torii.da_ingest.max_concurrent_compute_jobs,
        defaults::torii::DA_MAX_CONCURRENT_COMPUTE_JOBS
    );
    assert!(config.torii.da_ingest.max_concurrent_compute_jobs.get() > 0);
}
#[test]
fn da_ingest_compute_limit_override_reaches_actual_config() {
    let config = parse_actual_config(
        r"
[torii.da_ingest]
max_concurrent_compute_jobs = 3
",
    )
    .expect("nonzero DA compute limit should parse");
    assert_eq!(config.torii.da_ingest.max_concurrent_compute_jobs.get(), 3);
}
#[test]
fn da_ingest_compute_limit_rejects_zero() {
    let error = parse_actual_config(
        r"
[torii.da_ingest]
max_concurrent_compute_jobs = 0
",
    )
    .expect_err("zero DA compute limit must be rejected");
    assert!(
        error.contains("max_concurrent_compute_jobs"),
        "unexpected zero-limit diagnostic: {error}"
    );
}

#[test]
fn da_source_storage_budget_projects_default_and_override_and_refuses_zero() {
    let default = parse_actual_config("").unwrap();
    assert_eq!(
        default.torii.da_ingest.source_storage_budget_bytes.get(),
        32 << 30
    );
    // The default policy must fit the default budget: one hour of a 6 Mbit/s ladder for
    // four streams. Two parity shards protect at most four data shards of a fragment. Paid
    // streams share three quarters.
    let policy = default.torii.da_ingest.replication_policy.enforce(
        iroha_data_model::da::types::BlobClass::TaikaiSegment,
        Some(iroha_data_model::taikai::TaikaiAvailabilityClass::Hot),
        &iroha_data_model::da::types::RetentionPolicy::default(),
    );
    let retained = policy
        .0
        .hot_retention_secs
        .max(policy.0.cold_retention_secs)
        * (6_000_000 / 8)
        * 5
        / 3;
    let stream = default.torii.da_ingest.stream_storage_budget_bytes.get();
    assert!(retained < stream, "{retained} bytes exceed {stream}");
    let total = default.torii.da_ingest.source_storage_budget_bytes.get();
    assert!(4 * stream <= total - total / 4);
    assert_eq!(default.torii.da_ingest.stream_idle_secs.get(), 86_400);
    assert_eq!(default.torii.da_ingest.max_queued_compute_jobs.get(), 16);
    let custom =
        parse_actual_config("[torii.da_ingest]\nsource_storage_budget_bytes = 123456").unwrap();
    assert_eq!(
        custom.torii.da_ingest.source_storage_budget_bytes.get(),
        123456
    );
    let error =
        parse_actual_config("[torii.da_ingest]\nsource_storage_budget_bytes = 0").unwrap_err();
    assert!(error.contains("source_storage_budget_bytes"));
    for field in [
        "stream_storage_budget_bytes",
        "stream_idle_secs",
        "max_queued_compute_jobs",
    ] {
        let parse = |value| parse_actual_config(&format!("[torii.da_ingest]\n{field} = {value}"));
        assert!(parse(7).is_ok());
        assert!(parse(0).unwrap_err().contains(field));
    }
}
