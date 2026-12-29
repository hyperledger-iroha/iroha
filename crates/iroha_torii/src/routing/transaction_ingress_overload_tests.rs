use super::*;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    queue::Queue,
    state::{State, World},
};
use iroha_crypto::Algorithm;
use iroha_data_model::prelude::*;
use iroha_logger::Level;
use std::{
    num::{NonZeroU64, NonZeroUsize},
    sync::Arc,
    time::Duration,
};
fn signed_log_transaction(
    chain_id: &ChainId,
    key_pair: &KeyPair,
    label: &str,
) -> SignedTransaction {
    let authority = AccountId::new(key_pair.public_key().clone());
    TransactionBuilder::new(
        chain_id.clone(),
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([InstructionBox::from(Log::new(
        Level::INFO,
        label.to_owned(),
    ))])
    .sign(key_pair.private_key())
}
fn checked_transaction_ingress_keypair(seed: u8) -> KeyPair {
    checked_routing_fixture_keypair(
        seed,
        iroha_crypto::Algorithm::Ed25519,
        "ingress test fixture",
    )
}
#[test]
fn transaction_ingress_precheck_rejects_incoming_batch_over_retained_byte_budget() {
    let state = State::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let events: iroha_core::EventsSender = tokio::sync::broadcast::channel(8).0;
    let mut queue_cfg = iroha_config::parameters::actual::Queue {
        capacity: NonZeroUsize::new(32).unwrap(),
        capacity_per_user: NonZeroUsize::new(32).unwrap(),
        transaction_time_to_live: Duration::from_secs(60),
        ..Default::default()
    };
    queue_cfg.max_retained_bytes =
        NonZeroU64::new(Queue::retained_byte_cost_floor_for_transactions(1)).unwrap();
    let queue = Queue::from_config(queue_cfg, events);
    reject_ingress_if_queue_capacity_saturated(&queue, &state, 1).unwrap();
    let err = reject_ingress_if_queue_capacity_saturated(&queue, &state, 2).unwrap_err();
    match err {
        Error::PushIntoQueue {
            source,
            backpressure,
        } => {
            assert!(matches!(source.as_ref(), iroha_core::queue::Error::Full));
            assert!(backpressure.is_saturated());
        }
        other => panic!("expected queue backpressure error, got {other:?}"),
    }
}
#[tokio::test]
async fn transaction_ingress_allows_latency_saturated_queue_before_capacity() {
    let state = Arc::new(State::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    let events: iroha_core::EventsSender = tokio::sync::broadcast::channel(8).0;
    let queue = Arc::new(Queue::from_config(
        iroha_config::parameters::actual::Queue {
            capacity: NonZeroUsize::new(32).unwrap(),
            capacity_per_user: NonZeroUsize::new(32).unwrap(),
            transaction_time_to_live: Duration::from_secs(60),
            ..Default::default()
        },
        events,
    ));
    let chain_id: Arc<ChainId> = Arc::new("overload-chain".parse().unwrap());
    let first_key_pair = checked_transaction_ingress_keypair(0x9A);
    let first = signed_log_transaction(&chain_id, &first_key_pair, "first");
    handle_transaction(
        Arc::clone(&chain_id),
        Arc::clone(&queue),
        Arc::clone(&state),
        first,
    )
    .await
    .unwrap();
    queue.backdate_queued_transactions_for_tests(Duration::from_secs(3));
    let second_key_pair = checked_transaction_ingress_keypair(0x9B);
    let second = signed_log_transaction(&chain_id, &second_key_pair, "second");
    handle_transaction(
        Arc::clone(&chain_id),
        Arc::clone(&queue),
        Arc::clone(&state),
        second,
    )
    .await
    .unwrap();
    let pressure = queue.pressure_snapshot();
    assert!(pressure.saturated_by_age);
    assert!(!pressure.saturated_by_count);
    let backpressure = queue.current_backpressure();
    assert!(!backpressure.is_saturated());
    assert_eq!(backpressure.queued(), 2);
    assert_eq!(backpressure.capacity().get(), 32);
}
