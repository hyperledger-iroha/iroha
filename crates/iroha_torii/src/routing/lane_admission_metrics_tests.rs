use super::*;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    queue::Queue,
    state::{State, World},
};
use iroha_data_model::prelude::*;
use iroha_logger::Level;
use std::sync::Arc;
#[tokio::test]
async fn transaction_ingress_records_latency_histogram() {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    let state = Arc::new(iroha_core::state::State::new_for_testing(
        World::default(),
        kura,
        query,
    ));
    let events: iroha_core::EventsSender = tokio::sync::broadcast::channel(8).0;
    let queue_cfg = iroha_config::parameters::actual::Queue::default();
    let queue = Arc::new(Queue::from_config(queue_cfg, events));
    let chain_id: Arc<ChainId> = Arc::new("metrics_chain".parse().unwrap());
    let telemetry = MaybeTelemetry::for_tests();
    let key_pair = checked_routing_fixture_keypair(
        0x9C,
        iroha_crypto::Algorithm::Ed25519,
        "derive lane admission metrics fixture signer key",
    );
    let account_id = AccountId::new(key_pair.public_key().clone());
    let instruction = Log::new(Level::INFO, "ingress-metric".to_string());
    let tx = TransactionBuilder::new(
        chain_id.as_ref().clone(),
        account_id,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([InstructionBox::from(instruction)])
    .sign(key_pair.private_key());
    handle_transaction_with_metrics(
        Arc::clone(&chain_id),
        queue,
        state,
        tx,
        telemetry.clone(),
        iroha_torii_shared::uri::TRANSACTION,
    )
    .await
    .unwrap();
    let metrics = telemetry.metrics().await;
    let histogram = metrics
        .torii_lane_admission_latency_seconds
        .with_label_values(&["0", iroha_torii_shared::uri::TRANSACTION]);
    assert!(histogram.get_sample_count() >= 1);
}
