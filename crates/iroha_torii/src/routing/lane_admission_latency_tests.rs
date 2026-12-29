use super::*;
use iroha_config::parameters::actual::TelemetryProfile;
use iroha_core::telemetry::{StateTelemetry, Telemetry};
use iroha_data_model::nexus::LaneId;
use iroha_telemetry::metrics::global_or_default;
#[test]
fn telemetry_observation_records_without_actor_sync() {
    let metrics = global_or_default();
    let telemetry = Telemetry::from(StateTelemetry::new(metrics.clone(), true));
    let gate = MaybeTelemetry::from_profile(Some(telemetry), TelemetryProfile::Operator);
    let histogram = metrics
        .torii_lane_admission_latency_seconds
        .with_label_values(&["0", iroha_torii_shared::uri::TRANSACTION]);
    let before = histogram.get_sample_count();
    observe_lane_admission_latency(
        &gate,
        iroha_torii_shared::uri::TRANSACTION,
        LaneId::SINGLE,
        0.25,
    );
    assert_eq!(histogram.get_sample_count(), before + 1);
}
#[test]
fn route_stage_observation_records_without_actor_sync() {
    let metrics = global_or_default();
    let telemetry = Telemetry::from(StateTelemetry::new(metrics.clone(), true));
    let gate = MaybeTelemetry::from_profile(Some(telemetry), TelemetryProfile::Operator);
    let histogram = metrics
        .torii_route_stage_latency_seconds
        .with_label_values(&["transaction", "enqueue", "ok"]);
    let before = histogram.get_sample_count();
    observe_route_stage_latency(
        &gate,
        "transaction",
        "enqueue",
        "ok",
        Duration::from_micros(10),
    );
    assert_eq!(histogram.get_sample_count(), before + 1);
}
