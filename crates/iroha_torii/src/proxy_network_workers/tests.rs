//! Real worker/supervisor concurrency, physical ownership and failure propagation.
use super::*;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc as blocking_mpsc,
};
use tokio::{sync::oneshot, time::timeout};

struct OwnedWork {
    drops: Arc<AtomicUsize>,
    _memory: tokio::sync::OwnedSemaphorePermit,
}
impl Drop for OwnedWork {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

async fn serve_until_shutdown(shutdown: ShutdownSignal) -> std::io::Result<()> {
    shutdown.receive().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn blocked_admission_keeps_response_delivery_running() {
    let shutdown = ShutdownSignal::new();
    let (input_tx, input_rx) = mpsc::channel(1);
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = blocking_mpsc::channel();
    let (response_tx, response_rx) = oneshot::channel();
    input_tx.send(()).await.unwrap();
    let mut entered_tx = Some(entered_tx);
    let admission = tokio::spawn(run_work(
        input_rx,
        shutdown.clone(),
        runtime().unwrap(),
        move |()| {
            entered_tx.take().unwrap().send(()).unwrap();
            release_rx
                .recv_timeout(crate::test_utils::HOLD_LIMIT)
                .expect("response task must execute while admission blocks");
            std::future::ready(())
        },
    ));
    let response_shutdown = shutdown.clone();
    let response = tokio::spawn(async move {
        entered_rx.await.unwrap();
        tokio::task::yield_now().await;
        response_tx.send(()).unwrap();
        release_tx.send(()).unwrap();
        response_shutdown.receive().await;
        ToriiCriticalWorkerExit::StoppedByShutdown
    });
    timeout(crate::test_utils::HANG_LIMIT, response_rx)
        .await
        .unwrap()
        .unwrap();
    shutdown.send();
    let workers = vec![
        ToriiCriticalWorker {
            name: "admission",
            task: admission,
        },
        ToriiCriticalWorker {
            name: "response",
            task: response,
        },
    ];
    timeout(
        crate::test_utils::HANG_LIMIT,
        supervise_torii_critical_workers(shutdown.clone(), workers, serve_until_shutdown(shutdown)),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn request_receives_response_while_retaining_its_single_proxy_slot() {
    let shutdown = ShutdownSignal::new();
    let memory = Arc::new(tokio::sync::Semaphore::new(1));
    let drops = Arc::new(AtomicUsize::new(0));
    let (input_tx, input_rx) = mpsc::channel(1);
    let (entered_tx, entered_rx) = oneshot::channel();
    let (response_tx, response_rx) = oneshot::channel();
    let mut response_rx = Some(response_rx);
    let mut entered_tx = Some(entered_tx);
    input_tx
        .send(OwnedWork {
            drops: drops.clone(),
            _memory: memory.clone().acquire_owned().await.unwrap(),
        })
        .await
        .unwrap();
    let request_shutdown = shutdown.clone();
    let request = tokio::spawn(run_work(
        input_rx,
        shutdown.clone(),
        runtime().unwrap(),
        move |work| {
            let entered = entered_tx.take().unwrap();
            let response = response_rx.take().unwrap();
            let shutdown = request_shutdown.clone();
            async move {
                entered.send(()).unwrap();
                response.await.unwrap();
                drop(work);
                shutdown.send();
            }
        },
    ));
    let response_shutdown = shutdown.clone();
    let response_memory = memory.clone();
    let response = tokio::spawn(async move {
        entered_rx.await.unwrap();
        assert_eq!(response_memory.available_permits(), 0);
        response_tx.send(()).unwrap();
        response_shutdown.receive().await;
        ToriiCriticalWorkerExit::StoppedByShutdown
    });
    let workers = vec![
        ToriiCriticalWorker {
            name: "request",
            task: request,
        },
        ToriiCriticalWorker {
            name: "response",
            task: response,
        },
    ];
    timeout(
        crate::test_utils::HANG_LIMIT,
        supervise_torii_critical_workers(shutdown.clone(), workers, serve_until_shutdown(shutdown)),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    assert_eq!(memory.available_permits(), 1);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn shutdown_joins_physical_work_before_releasing_its_owner() {
    let shutdown = ShutdownSignal::new();
    let memory = Arc::new(tokio::sync::Semaphore::new(1));
    let drops = Arc::new(AtomicUsize::new(0));
    let (input_tx, input_rx) = mpsc::channel(1);
    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = blocking_mpsc::channel();
    let mut entered_tx = Some(entered_tx);
    input_tx
        .send(OwnedWork {
            drops: drops.clone(),
            _memory: memory.clone().acquire_owned().await.unwrap(),
        })
        .await
        .unwrap();
    let work = tokio::spawn(run_work(
        input_rx,
        shutdown.clone(),
        runtime().unwrap(),
        move |work| {
            entered_tx.take().unwrap().send(()).unwrap();
            release_rx
                .recv_timeout(crate::test_utils::HOLD_LIMIT)
                .expect("release physical worker");
            drop(work);
            std::future::ready(())
        },
    ));
    let workers = vec![ToriiCriticalWorker {
        name: "physical",
        task: work,
    }];
    let mut supervision = tokio::spawn(supervise_torii_critical_workers(
        shutdown.clone(),
        workers,
        serve_until_shutdown(shutdown.clone()),
    ));
    timeout(crate::test_utils::HANG_LIMIT, entered_rx)
        .await
        .unwrap()
        .unwrap();
    shutdown.send();
    assert!(
        timeout(Duration::from_millis(50), &mut supervision)
            .await
            .is_err()
    );
    assert_eq!(memory.available_permits(), 0);
    assert_eq!(drops.load(Ordering::SeqCst), 0);
    release_tx.send(()).unwrap();
    timeout(crate::test_utils::HANG_LIMIT, supervision)
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(memory.available_permits(), 1);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn physical_panic_reaches_critical_supervisor() {
    let shutdown = ShutdownSignal::new();
    let (input_tx, input_rx) = mpsc::channel(1);
    input_tx.send(()).await.unwrap();
    let task = tokio::spawn(run_work(
        input_rx,
        shutdown.clone(),
        runtime().unwrap(),
        |()| -> std::future::Ready<()> {
            // Measure unwind propagation and supervision, excluding the
            // process-global panic hook's diagnostic I/O and symbolization.
            std::panic::resume_unwind(Box::new("deliberate proxy physical-worker panic"));
        },
    ));
    let workers = vec![ToriiCriticalWorker {
        name: "physical",
        task,
    }];
    let result = timeout(
        crate::test_utils::HANG_LIMIT,
        supervise_torii_critical_workers(shutdown.clone(), workers, serve_until_shutdown(shutdown)),
    )
    .await
    .unwrap();
    assert_eq!(
        result.unwrap_err(),
        ToriiCriticalWorkerFailure::Panicked("physical")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn unexpected_channel_closure_fails_critical_supervision() {
    let shutdown = ShutdownSignal::new();
    let (input_tx, input_rx) = mpsc::channel::<()>(1);
    drop(input_tx);
    let task = tokio::spawn(run_work(
        input_rx,
        shutdown.clone(),
        runtime().unwrap(),
        |()| std::future::ready(()),
    ));
    let workers = vec![ToriiCriticalWorker {
        name: "physical",
        task,
    }];
    let result = timeout(
        crate::test_utils::HANG_LIMIT,
        supervise_torii_critical_workers(shutdown.clone(), workers, serve_until_shutdown(shutdown)),
    )
    .await
    .unwrap();
    assert_eq!(
        result.unwrap_err(),
        ToriiCriticalWorkerFailure::ExitedUnexpectedly("physical")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 1)]
async fn signalled_shutdown_drops_queued_owner_without_processing() {
    let shutdown = ShutdownSignal::new();
    let memory = Arc::new(tokio::sync::Semaphore::new(1));
    let drops = Arc::new(AtomicUsize::new(0));
    let (input_tx, input_rx) = mpsc::channel(1);
    input_tx
        .send(OwnedWork {
            drops: drops.clone(),
            _memory: memory.clone().acquire_owned().await.unwrap(),
        })
        .await
        .unwrap();
    shutdown.send();
    let result = run_work(
        input_rx,
        shutdown,
        runtime().unwrap(),
        |_| -> std::future::Ready<()> {
            panic!("queued work must not start after shutdown");
        },
    )
    .await;
    assert_eq!(result, ToriiCriticalWorkerExit::StoppedByShutdown);
    assert_eq!(memory.available_permits(), 1);
    assert_eq!(drops.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_hosted_request_that_panics_does_not_end_the_others() {
    let shutdown = ShutdownSignal::new();
    let (input_tx, input_rx) = mpsc::channel(1);
    let (served_tx, mut served_rx) = mpsc::channel(1);
    let worker = tokio::spawn(run_hosted(
        input_rx,
        shutdown.clone(),
        move |panics: bool| {
            let served = served_tx.clone();
            async move {
                if panics {
                    std::panic::resume_unwind(Box::new("deliberate hosted request panic"));
                }
                served.send(()).await.unwrap();
            }
        },
    ));
    input_tx.send(true).await.unwrap();
    input_tx.send(false).await.unwrap();
    timeout(crate::test_utils::HANG_LIMIT, served_rx.recv())
        .await
        .expect("the next request still runs")
        .unwrap();
    shutdown.send();
    assert_eq!(
        worker.await.unwrap(),
        ToriiCriticalWorkerExit::StoppedByShutdown
    );
}

#[test]
fn missing_runtime_returns_precise_error() {
    assert_eq!(
        runtime().unwrap_err(),
        "Torii proxy workers require an active Tokio runtime"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn unsupported_runtime_returns_precise_error() {
    assert_eq!(
        runtime().unwrap_err(),
        "Torii proxy workers require a multithreaded Tokio runtime"
    );
}

#[cfg(feature = "app_api")]
fn hosting_test_peer(seed: u8) -> Peer {
    let keypair =
        iroha_crypto::KeyPair::from_seed(vec![seed; 32], iroha_crypto::Algorithm::BlsNormal);
    Peer::new(
        "127.0.0.1:1337".parse().unwrap(),
        keypair.public_key().clone(),
    )
}

/// List `peer` as a current validator, whose hosted requests this node accepts.
#[cfg(feature = "app_api")]
fn register_hosting_test_peer(app: &SharedAppState, peer: &Peer) {
    let mut topology = app.state.commit_topology.block();
    topology.push(peer.id().clone());
    topology.commit();
}

/// One hosted request that `peer` forwards for the client at `remote_ip`.
#[cfg(feature = "app_api")]
fn hosted_message(peer: &Peer, remote_ip: Option<&str>) -> PeerMessage<iroha_core::NetworkMessage> {
    lane_message(
        peer,
        ToriiProxyRequestKindV1::HostedHttp(
            iroha_core::torii_proxy::ToriiHostedHttpProxyRequestV1 {
                service_name: "web_portal".to_owned(),
                service_version: "2026.02.0".to_owned(),
                replica_slot: 1,
                request_path: "/".to_owned(),
                method: "GET".to_owned(),
                query_string: None,
                headers: Vec::new(),
                body: Vec::new(),
                remote_ip: remote_ip.map(ToOwned::to_owned),
            },
        ),
    )
}

/// One request of `peer` for a lane.
#[cfg(feature = "app_api")]
fn lane_message(
    peer: &Peer,
    request: ToriiProxyRequestKindV1,
) -> PeerMessage<iroha_core::NetworkMessage> {
    let request = iroha_core::NetworkMessage::ToriiProxyRequest(Arc::new(ToriiProxyRequestV1 {
        schema_version: TORII_PROXY_REQUEST_VERSION_V1,
        request_id: Hash::new(b"hosted-request"),
        deadline_unix_ms: crate::torii_proxy_test_deadline_unix_ms(),
        hop_count: 0,
        max_hops: 3,
        visited_peer_ids: Vec::new(),
        request,
    }));
    let bytes = norito::to_bytes(&request).unwrap().len();
    PeerMessage::new(peer.clone(), request, bytes)
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn solana_shares_leave_the_sequential_worker_and_its_memory_free() {
    use iroha_sccp::solana::request::SolanaAttestationRequestV1;

    let app = crate::mk_app_state_for_tests();
    let network = iroha_core::IrohaNetwork::closed_for_tests();
    let peer = hosting_test_peer(0x7e);
    let (requests, mut request_rx) = mpsc::channel(1);
    let (hosted, mut hosted_rx) = mpsc::channel(1);
    let queues = WorkQueues { requests, hosted };
    let share =
        ToriiProxyRequestKindV1::SolanaShare(SolanaAttestationRequestV1::Clock { seconds: 600 });
    dispatch(&app, &network, &queues, lane_message(&peer, share.clone())).await;
    assert!(hosted_rx.try_recv().is_err(), "no node of this network");

    register_hosting_test_peer(&app, &peer);
    // Someone else uses all of the memory for requests that run one at a time.
    let Ok(_memory) = try_acquire_torii_proxy_receiver_memory(&app) else {
        panic!("nobody else uses it");
    };
    dispatch(&app, &network, &queues, lane_message(&peer, share)).await;
    let work = hosted_rx.try_recv().expect("an admitted request");
    assert!(matches!(
        &work.request.request,
        ToriiProxyRequestKindV1::SolanaShare(_)
    ));
    assert!(request_rx.try_recv().is_err());
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn hosted_requests_take_a_place_only_for_nodes_of_the_network() {
    let app = crate::mk_app_state_for_tests();
    let peer = hosting_test_peer(0x7a);
    let (network, mut actor) = iroha_core::IrohaNetwork::actor_admission_for_tests(
        hosting_test_peer(0x7b).id().clone(),
        std::collections::BTreeSet::from([peer.id().clone()]),
        std::num::NonZeroUsize::new(2).unwrap(),
    );
    let lane = &app.soracloud_hosting_lane;
    let (requests, _request_rx) = mpsc::channel(1);
    let (hosted, mut hosted_rx) = mpsc::channel(lane.capacity());
    let queues = WorkQueues { requests, hosted };
    let client = Some("203.0.113.5");

    dispatch(&app, &network, &queues, hosted_message(&peer, client)).await;
    let mut codes = Vec::new();
    actor.drain_posts(|post| {
        let iroha_core::NetworkMessage::ToriiProxyResponse(response) = &post.data else {
            panic!("expected a refusal");
        };
        codes.extend(
            response
                .response
                .headers
                .iter()
                .filter(|header| header.name == "x-iroha-reject-code")
                .map(|header| String::from_utf8(header.value.clone()).unwrap()),
        );
    });
    assert_eq!(codes, ["untrusted_proxy_ingress"]);
    assert!(hosted_rx.try_recv().is_err());
    assert_eq!(lane.available_permits(), lane.capacity());

    register_hosting_test_peer(&app, &peer);
    let credits = Arc::new(tokio::sync::Semaphore::new(1));
    let mut message = hosted_message(&peer, client);
    message.retain_authenticated_source_credit(Arc::clone(&credits).try_acquire_owned().unwrap());
    dispatch(&app, &network, &queues, message).await;
    assert_eq!(
        credits.available_permits(),
        1,
        "the transport has its buffers back although the request still waits"
    );
    let work = hosted_rx.try_recv().expect("an admitted request");
    assert!(matches!(
        &work.request.request,
        ToriiProxyRequestKindV1::HostedHttp(hosted) if hosted.remote_ip.as_deref() == client
    ));
    assert_eq!(lane.available_permits(), lane.capacity() - 1);
    drop(work);
    assert_eq!(lane.available_permits(), lane.capacity());
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn hosting_counts_each_client_across_all_peers() {
    let app = crate::mk_app_state_for_tests();
    let network = iroha_core::IrohaNetwork::closed_for_tests();
    let peers = [hosting_test_peer(0x7c), hosting_test_peer(0x7d)];
    for peer in &peers {
        register_hosting_test_peer(&app, peer);
    }
    let (requests, _request_rx) = mpsc::channel(1);
    let (hosted, mut hosted_rx) = mpsc::channel(app.soracloud_hosting_lane.capacity());
    let queues = WorkQueues { requests, hosted };
    let share = app.soracloud_hosted_http.max_inflight_per_client.get();
    // One IPv6 network is one client. Senders that state no usable address share one key.
    for clients in [
        [Some("2001:db8:1:2::1"), Some("2001:db8:1:2:ffff::9")],
        [None, Some("not an address")],
    ] {
        for index in 0..=share {
            let message = hosted_message(&peers[index % 2], clients[index % 2]);
            dispatch(&app, &network, &queues, message).await;
        }
        dispatch(
            &app,
            &network,
            &queues,
            hosted_message(&peers[0], Some("203.0.113.6")),
        )
        .await;
        let mut admitted = Vec::new();
        while let Ok(work) = hosted_rx.try_recv() {
            admitted.push(work);
        }
        assert_eq!(
            admitted.len(),
            share + 1,
            "one client has its share, and another still has room"
        );
    }
}

#[cfg(feature = "app_api")]
#[tokio::test]
async fn response_dispatch_ignores_full_admission_queues_and_separate_proxy_slots() {
    let app = crate::mk_app_state_for_tests();
    // Every peer may hold its locally originated quorum collector at once.
    // Receiving another peer's request must remain possible in that state.
    let local_collector = crate::try_acquire_torii_proxy_memory(&app).unwrap();
    let network = iroha_core::IrohaNetwork::closed_for_tests();
    let keypair =
        iroha_crypto::KeyPair::from_seed(vec![0x79; 32], iroha_crypto::Algorithm::Ed25519);
    let peer = Peer::new(
        "127.0.0.1:1337".parse().unwrap(),
        keypair.public_key().clone(),
    );
    let (requests, request_rx) = mpsc::channel(1);
    let (hosted, _hosted_rx) = mpsc::channel(1);
    let queues = WorkQueues { requests, hosted };
    let route = iroha_core::queue::RoutingDecision::new(
        iroha_model_base::topology::LaneId::SINGLE,
        iroha_model_base::topology::DataSpaceId::UNIVERSAL,
    );
    let request = Arc::new(ToriiProxyRequestV1 {
        schema_version: TORII_PROXY_REQUEST_VERSION_V1,
        request_id: Hash::new(b"held-request"),
        deadline_unix_ms: crate::torii_proxy_test_deadline_unix_ms(),
        hop_count: 0,
        max_hops: 3,
        visited_peer_ids: Vec::new(),
        request: ToriiProxyRequestKindV1::SignedQueryRouteScan {
            query_bytes: Vec::new(),
            expected_route: iroha_core::torii_proxy::ToriiRouteHintV1::from(route),
            response_format: iroha_core::torii_proxy::ToriiProxyResponseFormatV1::Norito,
        },
    });
    let request_payload = iroha_core::NetworkMessage::ToriiProxyRequest(request);
    let bytes = norito::to_bytes(&request_payload).unwrap().len();
    dispatch(
        &app,
        &network,
        &queues,
        PeerMessage::new(peer.clone(), request_payload, bytes),
    )
    .await;
    assert_eq!(queues.requests.capacity(), 0);
    assert_eq!(app.torii_proxy_memory_inflight.available_permits(), 0);
    assert_eq!(
        app.torii_proxy_receiver_memory_inflight.available_permits(),
        0
    );
    let request_id = Hash::new(b"independent-response");
    let (response_tx, response_rx) = oneshot::channel();
    let _waiter = crate::register_torii_proxy_pending_waiter(
        &app,
        (request_id, peer.id().clone()),
        response_tx,
        usize::MAX,
    );
    let expected = ToriiProxyHttpResponseV1 {
        status_code: 202,
        headers: Vec::new(),
        body: b"response".to_vec(),
    };
    let response = iroha_core::NetworkMessage::ToriiProxyResponse(Box::new(ToriiProxyResponseV1 {
        schema_version: TORII_PROXY_RESPONSE_VERSION_V1,
        request_id,
        response: expected.clone(),
    }));
    let bytes = norito::to_bytes(&response).unwrap().len();
    timeout(
        crate::test_utils::HANG_LIMIT,
        dispatch(
            &app,
            &network,
            &queues,
            PeerMessage::new(peer, response, bytes),
        ),
    )
    .await
    .unwrap();
    assert_eq!(response_rx.await.unwrap(), expected);
    assert_eq!(queues.requests.capacity(), 0);
    assert_eq!(app.torii_proxy_memory_inflight.available_permits(), 0);
    assert_eq!(
        app.torii_proxy_receiver_memory_inflight.available_permits(),
        0
    );
    drop(request_rx);
    assert_eq!(
        app.torii_proxy_receiver_memory_inflight.available_permits(),
        1
    );
    assert_eq!(app.torii_proxy_memory_inflight.available_permits(), 0);
    drop(local_collector);
    assert_eq!(app.torii_proxy_memory_inflight.available_permits(), 1);
}
