use super::*;
use iroha_config::parameters::actual::TelemetryProfile;
use iroha_core::{
    kura::Kura,
    query::store::LiveQueryStore,
    queue::Queue,
    state::{State, World},
    telemetry::{StateTelemetry, Telemetry},
};
use iroha_crypto::KeyPair;
use iroha_data_model::{
    prelude::*,
    query::{
        QueryRequest, SingularQueryBox, executor::prelude::FindParameters,
        runtime::prelude::FindAbiVersion,
    },
};
use iroha_logger::Level;
use iroha_telemetry::metrics::Metrics;
use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex as StdMutex},
    time::{Duration, Instant},
};
const VERIFY_WARMUP_SAMPLES: usize = 128;
const VERIFY_SAMPLES: usize = 4_096;
const QUERY_WARMUP_SAMPLES: usize = 64;
const QUERY_SAMPLES: usize = 2_048;
const TX_WARMUP_SAMPLES: usize = 32;
const TX_SAMPLES: usize = 1_024;
const LIMITER_WARMUP_SAMPLES: usize = 128;
const LIMITER_WORKERS: usize = 16;
const LIMITER_OPS_PER_WORKER: usize = 1_024;
fn direct_metrics_telemetry() -> MaybeTelemetry {
    let metrics = Arc::new(Metrics::default());
    let telemetry = Telemetry::from(StateTelemetry::new(metrics, true));
    MaybeTelemetry::from_profile(Some(telemetry), TelemetryProfile::Operator)
}
fn signed_find_abi_version(key_pair: &KeyPair) -> SignedQuery {
    let authority = AccountId::new(key_pair.public_key().clone());
    QueryRequest::Singular(SingularQueryBox::FindAbiVersion(FindAbiVersion))
        .with_authority(authority)
        .sign(key_pair)
}
fn signed_find_parameters(key_pair: &KeyPair) -> SignedQuery {
    let authority = AccountId::new(key_pair.public_key().clone());
    QueryRequest::Singular(SingularQueryBox::FindParameters(FindParameters))
        .with_authority(authority)
        .sign(key_pair)
}
fn print_hot_profile(
    kind: &str,
    samples: Vec<Duration>,
    warmup_samples: usize,
    concurrency: usize,
    wall_time: Duration,
) {
    crate::profile_stats::print_profile(
        "hot_path",
        kind,
        samples,
        warmup_samples,
        concurrency,
        wall_time,
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "load profile; run explicitly with --ignored --nocapture"]
async fn torii_hot_path_load_profile() {
    let key_pair = checked_routing_fixture_keypair(
        0x9D,
        iroha_crypto::Algorithm::Ed25519,
        "derive hot-path query profile fixture key",
    );
    for _ in 0..VERIFY_WARMUP_SAMPLES {
        let signed_query = signed_find_abi_version(&key_pair);
        let verified = verify_signed_query_request(signed_query).unwrap();
        std::hint::black_box(verified);
    }
    let signed_queries = (0..VERIFY_SAMPLES)
        .map(|_| signed_find_abi_version(&key_pair))
        .collect::<Vec<_>>();
    let mut verify_samples = Vec::with_capacity(VERIFY_SAMPLES);
    let wall_start = Instant::now();
    for signed_query in signed_queries {
        let start = Instant::now();
        let verified = verify_signed_query_request(signed_query).unwrap();
        std::hint::black_box(verified);
        verify_samples.push(start.elapsed());
    }
    print_hot_profile(
        "signed_query_verify_direct",
        verify_samples,
        VERIFY_WARMUP_SAMPLES,
        1,
        wall_start.elapsed(),
    );
    let query_store = LiveQueryStore::start_test();
    let query_state = Arc::new(State::new_for_testing(
        World::new(),
        Kura::blank_kura_for_testing(),
        query_store.clone(),
    ));
    let query_telemetry = direct_metrics_telemetry();
    for _ in 0..QUERY_WARMUP_SAMPLES {
        let response = handle_queries_with_opts(
            query_store.clone(),
            Arc::clone(&query_state),
            signed_find_abi_version(&key_pair),
            query_telemetry.clone(),
            crate::NoritoQuery(QueryOptions::default()),
            crate::utils::ResponseFormat::Norito,
        )
        .await
        .unwrap();
        std::hint::black_box(response);
    }
    let signed_queries = (0..QUERY_SAMPLES)
        .map(|_| signed_find_abi_version(&key_pair))
        .collect::<Vec<_>>();
    let mut query_samples = Vec::with_capacity(QUERY_SAMPLES);
    let wall_start = Instant::now();
    for signed_query in signed_queries {
        let start = Instant::now();
        let response = handle_queries_with_opts(
            query_store.clone(),
            Arc::clone(&query_state),
            signed_query,
            query_telemetry.clone(),
            crate::NoritoQuery(QueryOptions::default()),
            crate::utils::ResponseFormat::Norito,
        )
        .await
        .unwrap();
        std::hint::black_box(response);
        query_samples.push(start.elapsed());
    }
    print_hot_profile(
        "query_find_abi_norito_with_direct_metrics",
        query_samples,
        QUERY_WARMUP_SAMPLES,
        1,
        wall_start.elapsed(),
    );
    for _ in 0..QUERY_WARMUP_SAMPLES {
        let response = handle_queries_with_opts(
            query_store.clone(),
            Arc::clone(&query_state),
            signed_find_parameters(&key_pair),
            query_telemetry.clone(),
            crate::NoritoQuery(QueryOptions::default()),
            crate::utils::ResponseFormat::Norito,
        )
        .await
        .unwrap();
        std::hint::black_box(response);
    }
    let signed_queries = (0..QUERY_SAMPLES)
        .map(|_| signed_find_parameters(&key_pair))
        .collect::<Vec<_>>();
    let mut parameter_query_samples = Vec::with_capacity(QUERY_SAMPLES);
    let wall_start = Instant::now();
    for signed_query in signed_queries {
        let start = Instant::now();
        let response = handle_queries_with_opts(
            query_store.clone(),
            Arc::clone(&query_state),
            signed_query,
            query_telemetry.clone(),
            crate::NoritoQuery(QueryOptions::default()),
            crate::utils::ResponseFormat::Norito,
        )
        .await
        .unwrap();
        std::hint::black_box(response);
        parameter_query_samples.push(start.elapsed());
    }
    print_hot_profile(
        "query_find_parameters_norito_with_direct_metrics",
        parameter_query_samples,
        QUERY_WARMUP_SAMPLES,
        1,
        wall_start.elapsed(),
    );
    let tx_state = Arc::new(State::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    ));
    let tx_capacity = (TX_SAMPLES + TX_WARMUP_SAMPLES) * 2;
    let events: iroha_core::EventsSender = tokio::sync::broadcast::channel(tx_capacity).0;
    let queue_cfg = iroha_config::parameters::actual::Queue {
        capacity: NonZeroUsize::new(tx_capacity).unwrap(),
        capacity_per_user: NonZeroUsize::new(tx_capacity).unwrap(),
        transaction_time_to_live: Duration::from_secs(60),
        ..Default::default()
    };
    let tx_queue = Arc::new(Queue::from_config(queue_cfg, events));
    let chain_id: Arc<ChainId> = Arc::new("torii_load_profile_chain".parse().unwrap());
    let tx_key_pair = checked_routing_fixture_keypair(
        0x9E,
        iroha_crypto::Algorithm::Ed25519,
        "derive hot-path transaction profile fixture key",
    );
    let tx_authority = AccountId::new(tx_key_pair.public_key().clone());
    let tx_telemetry = direct_metrics_telemetry();
    for index in 0..TX_WARMUP_SAMPLES {
        let instruction = Log::new(Level::INFO, format!("torii-load-profile-warmup-{index}"));
        let tx = TransactionBuilder::new(
            chain_id.as_ref().clone(),
            tx_authority.clone(),
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([InstructionBox::from(instruction)])
        .sign(tx_key_pair.private_key());
        let decision = handle_transaction_with_metrics(
            Arc::clone(&chain_id),
            Arc::clone(&tx_queue),
            Arc::clone(&tx_state),
            tx,
            tx_telemetry.clone(),
            iroha_torii_shared::uri::TRANSACTION,
        )
        .await
        .unwrap();
        std::hint::black_box(decision);
    }
    let transactions = (0..TX_SAMPLES)
        .map(|index| {
            let instruction = Log::new(Level::INFO, format!("torii-load-profile-{index}"));
            TransactionBuilder::new(
                chain_id.as_ref().clone(),
                tx_authority.clone(),
                iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
            )
            .with_instructions([InstructionBox::from(instruction)])
            .sign(tx_key_pair.private_key())
        })
        .collect::<Vec<_>>();
    let mut tx_samples = Vec::with_capacity(TX_SAMPLES);
    let wall_start = Instant::now();
    for tx in transactions {
        let start = Instant::now();
        let decision = handle_transaction_with_metrics(
            Arc::clone(&chain_id),
            Arc::clone(&tx_queue),
            Arc::clone(&tx_state),
            tx,
            tx_telemetry.clone(),
            iroha_torii_shared::uri::TRANSACTION,
        )
        .await
        .unwrap();
        std::hint::black_box(decision);
        tx_samples.push(start.elapsed());
    }
    print_hot_profile(
        "transaction_admission_with_direct_metrics",
        tx_samples,
        TX_WARMUP_SAMPLES,
        1,
        wall_start.elapsed(),
    );
    let limiter = crate::limits::RateLimiter::new(Some(1_000_000), Some(1_000_000));
    for index in 0..LIMITER_WARMUP_SAMPLES {
        let key = format!("load-profile-warmup-{index}");
        assert!(limiter.allow(&key).await);
    }
    let limiter_samples = Arc::new(StdMutex::new(Vec::with_capacity(
        LIMITER_WORKERS * LIMITER_OPS_PER_WORKER,
    )));
    let mut handles = Vec::with_capacity(LIMITER_WORKERS);
    let wall_start = Instant::now();
    for worker in 0..LIMITER_WORKERS {
        let limiter = limiter.clone();
        let limiter_samples = Arc::clone(&limiter_samples);
        handles.push(tokio::spawn(async move {
            for index in 0..LIMITER_OPS_PER_WORKER {
                let key = format!("load-profile-{worker}-{index}");
                let start = Instant::now();
                let allowed = limiter.allow(&key).await;
                let elapsed = start.elapsed();
                assert!(allowed);
                limiter_samples.lock().unwrap().push(elapsed);
            }
        }));
    }
    for handle in handles {
        handle.await.unwrap();
    }
    let limiter_samples = Arc::try_unwrap(limiter_samples)
        .unwrap()
        .into_inner()
        .unwrap();
    print_hot_profile(
        "preauth_rate_limiter_distinct_keys_concurrent",
        limiter_samples,
        LIMITER_WARMUP_SAMPLES,
        LIMITER_WORKERS,
        wall_start.elapsed(),
    );
    let limiter = crate::limits::RateLimiter::new(Some(1_000_000), Some(1_000_000));
    for _ in 0..LIMITER_WARMUP_SAMPLES {
        assert!(limiter.allow("load-profile-shared-key").await);
    }
    let limiter_samples = Arc::new(StdMutex::new(Vec::with_capacity(
        LIMITER_WORKERS * LIMITER_OPS_PER_WORKER,
    )));
    let mut handles = Vec::with_capacity(LIMITER_WORKERS);
    let wall_start = Instant::now();
    for _ in 0..LIMITER_WORKERS {
        let limiter = limiter.clone();
        let limiter_samples = Arc::clone(&limiter_samples);
        handles.push(tokio::spawn(async move {
            for _ in 0..LIMITER_OPS_PER_WORKER {
                let start = Instant::now();
                let allowed = limiter.allow("load-profile-shared-key").await;
                let elapsed = start.elapsed();
                assert!(allowed);
                limiter_samples.lock().unwrap().push(elapsed);
            }
        }));
    }
    for handle in handles {
        handle.await.unwrap();
    }
    let limiter_samples = Arc::try_unwrap(limiter_samples)
        .unwrap()
        .into_inner()
        .unwrap();
    print_hot_profile(
        "preauth_rate_limiter_same_key_concurrent",
        limiter_samples,
        LIMITER_WARMUP_SAMPLES,
        LIMITER_WORKERS,
        wall_start.elapsed(),
    );
}
