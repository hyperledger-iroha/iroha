//! Separately supervised proxy response delivery and bounded physical admission work.
use super::*;
use iroha_p2p::{
    network::{
        SubscriberFilter,
        message::{SubscriberRoute, Topic},
    },
    peer::message::{PeerMessage, PeerMessageRetentionGuard},
};
use tokio::{
    runtime::{Handle, RuntimeFlavor},
    sync::mpsc,
};

/// One admitted request, including its complete proxy working set and transport owner.
pub struct RequestWork {
    peer: Peer,
    request: Arc<ToriiProxyRequestV1>,
    proxy_memory: ToriiProxyMemoryReservation,
    transport: PeerMessageRetentionGuard,
}

/// One hosted request or Solana share, including its place in a lane.
///
/// The place bounds the memory of the request. The transport's own buffers are free again before
/// it runs, because a tenant or the endpoints of Solana decide how long it takes.
pub struct HostedWork {
    peer: Peer,
    request: Arc<ToriiProxyRequestV1>,
    permit: LanePlace,
}

/// The permit of a lane, whichever it is. The place is free again when this is dropped.
type LanePlace = Box<dyn Send>;

/// Where the message pump sends the two kinds of incoming work.
pub struct WorkQueues {
    /// Transactions, queries and reads, executed one at a time.
    pub requests: mpsc::Sender<RequestWork>,
    /// Requests that run side by side. The place in each entry bounds the queue.
    pub hosted: mpsc::Sender<HostedWork>,
}

/// Validate the executor before publishing any child or channel endpoint.
fn runtime() -> Result<Handle, &'static str> {
    let handle =
        Handle::try_current().map_err(|_| "Torii proxy workers require an active Tokio runtime")?;
    if handle.runtime_flavor() != RuntimeFlavor::MultiThread {
        return Err("Torii proxy workers require a multithreaded Tokio runtime");
    }
    Ok(handle)
}

/// One sequential physical worker. Inline ownership survives cancellation during synchronous work.
async fn run_work<T, F, Fut>(
    mut input: mpsc::Receiver<T>,
    shutdown: ShutdownSignal,
    runtime: Handle,
    mut process: F,
) -> ToriiCriticalWorkerExit
where
    F: FnMut(T) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    loop {
        let next = tokio::select! {
            biased;
            () = shutdown.receive() => return ToriiCriticalWorkerExit::StoppedByShutdown,
            next = input.recv() => next,
        };
        let Some(work) = next else {
            return if shutdown.is_sent() {
                ToriiCriticalWorkerExit::StoppedByShutdown
            } else {
                ToriiCriticalWorkerExit::UnexpectedExit
            };
        };
        // This is a separate supervised task from the response pump. Handing off its
        // executor core also permits response progress on a one-worker runtime. The
        // original request deadline remains in the message and all existing handlers.
        // No per-request task, detached blocking writer or unbounded queue is created.
        tokio::task::block_in_place(|| runtime.block_on(process(work)));
        tokio::task::yield_now().await;
    }
}

/// Execute hosted requests and Solana shares side by side.
///
/// A tenant or an endpoint of Solana decides how long its request takes. The other worker is
/// sequential, so one slow request would stop every transaction and query that peers send to this
/// node.
async fn run_hosted<T, F, Fut>(
    mut input: mpsc::Receiver<T>,
    shutdown: ShutdownSignal,
    process: F,
) -> ToriiCriticalWorkerExit
where
    F: Fn(T) -> Fut,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    use crate::panic_recovery::catch_async_recoverable;

    // Dropping the set at shutdown cancels the requests it still holds.
    let mut active = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            biased;
            () = shutdown.receive() => return ToriiCriticalWorkerExit::StoppedByShutdown,
            Some(finished) = active.join_next(), if !active.is_empty() => {
                // The tenant boundary contains its own panics. A panic elsewhere costs the node
                // one answer, which the sender's deadline replaces, and not its other requests.
                if !matches!(finished, Ok(Ok(()))) {
                    iroha_logger::error!("a hosted request from a peer ended without an answer");
                }
            }
            next = input.recv() => match next {
                Some(work) => { active.spawn(catch_async_recoverable(process(work))); }
                None if shutdown.is_sent() => return ToriiCriticalWorkerExit::StoppedByShutdown,
                None => return ToriiCriticalWorkerExit::UnexpectedExit,
            },
        }
    }
}

/// Start the exact three-child topology after validating its execution context.
pub fn start(
    app: SharedAppState,
    network: iroha_core::IrohaNetwork,
    shutdown: ShutdownSignal,
) -> Result<[ToriiCriticalWorker; 3], &'static str> {
    let runtime = runtime()?;
    let (request_tx, request_rx) = mpsc::channel(1);
    let request_app = app.clone();
    let request_network = network.clone();
    let request_task = runtime.spawn(run_work(
        request_rx,
        shutdown.clone(),
        runtime.clone(),
        move |work: RequestWork| {
            let app = request_app.clone();
            let network = request_network.clone();
            async move {
                let RequestWork {
                    peer,
                    request,
                    proxy_memory,
                    transport,
                } = work;
                process_incoming_torii_proxy_request(
                    app,
                    network,
                    peer,
                    request,
                    Some(proxy_memory),
                )
                .await;
                drop(transport);
            }
        },
    ));
    let (hosted_tx, hosted_rx) = mpsc::channel(
        app.soracloud_hosting_lane
            .capacity()
            .saturating_add(sccp::solana::PEER_REQUESTS),
    );
    let hosted_app = app.clone();
    let hosted_network = network.clone();
    let hosted_task = runtime.spawn(run_hosted(
        hosted_rx,
        shutdown.clone(),
        move |work: HostedWork| {
            let app = hosted_app.clone();
            let network = hosted_network.clone();
            async move {
                let HostedWork {
                    peer,
                    request,
                    permit,
                } = work;
                process_incoming_torii_proxy_request(app, network, peer, request, None).await;
                drop(permit);
            }
        },
    ));
    let queues = WorkQueues {
        requests: request_tx,
        hosted: hosted_tx,
    };
    let response_task = runtime.spawn(pump(app, network, shutdown, queues));
    Ok([
        ToriiCriticalWorker {
            name: "torii_proxy_network",
            task: response_task,
        },
        ToriiCriticalWorker {
            name: "torii_proxy_request",
            task: request_task,
        },
        ToriiCriticalWorker {
            name: "torii_proxy_hosted_http",
            task: hosted_task,
        },
    ])
}

/// Deliver responses without executing admission or polling its blocking future.
async fn pump(
    app: SharedAppState,
    network: iroha_core::IrohaNetwork,
    shutdown: ShutdownSignal,
    queues: WorkQueues,
) -> ToriiCriticalWorkerExit {
    let (mut tx, mut rx) = mpsc::channel(network.subscriber_queue_cap().get());
    let filter = SubscriberFilter::topics_for_route([Topic::Control], SubscriberRoute::ToriiProxy);
    loop {
        if shutdown.is_sent() {
            return ToriiCriticalWorkerExit::StoppedByShutdown;
        }
        match network.subscribe_to_peers_messages_with_filter(tx, filter.clone()) {
            Ok(()) => break,
            Err(returned) => {
                tx = returned;
                tokio::select! {
                    () = shutdown.receive() => return ToriiCriticalWorkerExit::StoppedByShutdown,
                    () = tokio::time::sleep(Duration::from_millis(50)) => {}
                }
            }
        }
    }
    loop {
        let next = tokio::select! {
            biased;
            () = shutdown.receive() => return ToriiCriticalWorkerExit::StoppedByShutdown,
            next = rx.recv() => next,
        };
        let Some(message) = next else {
            return if shutdown.is_sent() {
                ToriiCriticalWorkerExit::StoppedByShutdown
            } else {
                ToriiCriticalWorkerExit::UnexpectedExit
            };
        };
        dispatch(&app, &network, &queues, message).await;
    }
}

/// Admit one hosted request to the hosting lane.
///
/// A sender that may not delegate requests is refused first, so it cannot take any place in the
/// lane. The client counts by the address that the sender determined, as it does at the gateway. A
/// malformed address counts as an unknown one here, and execution refuses the request.
///
/// The client counts across all senders. With one share per sender, any client could use up a
/// service's places here by going through two nodes. The price is that a faulty registered node
/// can name the address of a client and take its places. That node could also refuse the client.
fn admit_hosted(
    app: &AppState,
    peer: &Peer,
    hosted: &iroha_core::torii_proxy::ToriiHostedHttpProxyRequestV1,
) -> Result<tenant_lane::PeerLanePermit, IncomingProxyRefusal> {
    #[cfg(feature = "app_api")]
    if !torii_proxy_authenticated_peer_is_trusted(app, peer.id()) {
        return Err(IncomingProxyRefusal::UntrustedIngress);
    }
    let client = hosted
        .remote_ip
        .as_deref()
        .and_then(|address| address.parse().ok());
    app.soracloud_hosting_lane
        .try_acquire(peer.id(), client, &hosted.service_name)
        .ok_or(IncomingProxyRefusal::Capacity)
}

/// Admit the request of `peer` for this node's Solana share to the lane of that node.
fn admit_share(app: &AppState, peer: &Peer) -> Result<LanePlace, IncomingProxyRefusal> {
    #[cfg(feature = "app_api")]
    if !torii_proxy_authenticated_peer_is_trusted(app, peer.id()) {
        return Err(IncomingProxyRefusal::UntrustedIngress);
    }
    Ok(Box::new(sccp::solana::admit_peer(app, peer.id())?))
}

/// Transfer each retained message to its final bounded owner, or drop it on explicit backpressure.
pub async fn dispatch(
    app: &SharedAppState,
    network: &iroha_core::IrohaNetwork,
    queues: &WorkQueues,
    message: PeerMessage<iroha_core::NetworkMessage>,
) {
    let (peer, _authenticated_via, payload, _bytes, transport) = message.into_parts();
    match payload {
        iroha_core::NetworkMessage::ToriiProxyRequest(request) => {
            let place = match &request.request {
                ToriiProxyRequestKindV1::HostedHttp(hosted) => {
                    let place = admit_hosted(app, &peer, hosted);
                    Some(place.map(|permit| -> LanePlace { Box::new(permit) }))
                }
                ToriiProxyRequestKindV1::SolanaShare(_) => Some(admit_share(app, &peer)),
                _ => None,
            };
            if let Some(place) = place {
                let request_id = request.request_id;
                let deadline_unix_ms = request.deadline_unix_ms;
                let admitted = place.and_then(|permit| {
                    let work = HostedWork {
                        peer: peer.clone(),
                        // The lane bounds this copy. The original stays with the transport's
                        // guard, which has to outlive it, and both end here.
                        request: Arc::new(ToriiProxyRequestV1::clone(&request)),
                        permit,
                    };
                    drop((request, transport));
                    queues
                        .hosted
                        .try_send(work)
                        .map_err(|_| IncomingProxyRefusal::Capacity)
                });
                if let Err(refusal) = admitted {
                    refuse_incoming_torii_proxy_request(
                        network,
                        &peer,
                        request_id,
                        deadline_unix_ms,
                        refusal,
                    );
                }
                return;
            }
            let proxy_memory = if let Ok(reservation) = try_acquire_torii_proxy_receiver_memory(app)
            {
                reservation
            } else {
                refuse_incoming_torii_proxy_request(
                    network,
                    &peer,
                    request.request_id,
                    request.deadline_unix_ms,
                    IncomingProxyRefusal::Capacity,
                );
                return;
            };
            let work = RequestWork {
                peer,
                request,
                proxy_memory,
                transport,
            };
            if let Err(error) = queues.requests.try_send(work) {
                let work = error.into_inner();
                refuse_incoming_torii_proxy_request(
                    network,
                    &work.peer,
                    work.request.request_id,
                    work.request.deadline_unix_ms,
                    IncomingProxyRefusal::Capacity,
                );
            }
        }
        iroha_core::NetworkMessage::ToriiProxyResponse(response) => {
            process_incoming_torii_proxy_response(app, peer.id().clone(), *response).await;
            drop(transport);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests;
