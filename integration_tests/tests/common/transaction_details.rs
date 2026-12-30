//! Finite local Torii read budgets for tests that compare complete committed frames.
//! These values affect HTTP queries only. Signed transaction and proof limits stay fixed.

/// Smallest tested phase that funds the exact-cap carrier and complete response.
const FIXTURE_QUERY_PHASE_BYTES: u64 = 24 * 1024 * 1024;
/// Complete local HTTP query reservation, including cumulative codec allocations.
const FIXTURE_QUERY_WORKING_SET_BYTES: u64 =
    iroha_config::parameters::defaults::torii::QUERY_FANOUT_FIXED_OVERHEAD_BYTES_V1
        + iroha_config::parameters::defaults::torii::QUERY_FANOUT_PREBODY_UNITS_V1
            * FIXTURE_QUERY_PHASE_BYTES;
/// One complete fanout reservation plus the original one-quarter ingress partition.
const FIXTURE_QUERY_AGGREGATE_BYTES: u64 = (FIXTURE_QUERY_WORKING_SET_BYTES
    * iroha_config::parameters::defaults::torii::QUERY_MEMORY_INGRESS_POOL_DIVISOR_V1)
    .div_ceil(iroha_config::parameters::defaults::torii::QUERY_MEMORY_INGRESS_POOL_DIVISOR_V1 - 1);

pub(super) fn maximum_frame_budget(layer: &mut iroha_config_base::toml::Writer<'_>) {
    // Full details must fund cold decoding and response encoding together.
    // A 20 MiB phase reads the carrier but still refuses its response;
    // 24 MiB completes the exact-cap control with finite local reservations.
    layer.write(
        ["torii", "max_content_len"],
        i64::try_from(FIXTURE_QUERY_PHASE_BYTES)
            .expect("finite fixture query phase fits configuration"),
    );
    layer.write(
        ["torii", "query_fanout_max_retained_bytes"],
        i64::try_from(FIXTURE_QUERY_AGGREGATE_BYTES)
            .expect("finite fixture query aggregate fits configuration"),
    );
    layer.write(
        ["torii", "query_fanout_max_working_set_bytes"],
        i64::try_from(FIXTURE_QUERY_WORKING_SET_BYTES)
            .expect("finite fixture query working set fits configuration"),
    );
}
