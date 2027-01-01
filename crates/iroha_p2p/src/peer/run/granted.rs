//! Mandatory grant-framed peer lifetime, after the authenticated identity handshake.
use super::super::receive_credit::{negotiation, stream::CreditStream};
use super::*;
use crate::{TransportAdmissionClass as Class, network::sampled_log::warn_sampled};
use std::task::Poll;

/// A pending FIFO already registered this task's waker. Only its first rank
/// matters in this poll, but the next poll must start at the full weighted cursor.
fn post_poll_ranks(cursor: usize) -> impl Iterator<Item = (usize, usize)> {
    let mut seen = [false; Class::COUNT];
    (0..Class::SCHEDULE.len()).filter_map(move |offset| {
        let rank = (cursor + offset) % Class::SCHEDULE.len();
        let i = Class::SCHEDULE[rank].index();
        (!std::mem::replace(&mut seen[i], true)).then_some((rank, i))
    })
}

/// Poll ready semantic FIFOs in rotating order, without removing a post whose
/// class cannot yet enter the writer. Every removed post transfers its owner.
pub(super) async fn next_post<T>(
    receivers: &mut [post_channel::Receiver<RetainedPost<T>>; Class::COUNT],
    eligible: [bool; Class::COUNT],
    cursor: &mut usize,
) -> Option<RetainedPost<T>> {
    std::future::poll_fn(|cx| {
        let mut open = false;
        for (rank, i) in post_poll_ranks(*cursor) {
            if !eligible[i] {
                // Even a closed FIFO can own a post waiting for writer space.
                open = open || !receivers[i].is_closed() || !receivers[i].is_empty();
                continue;
            }
            match receivers[i].poll_recv(cx) {
                Poll::Ready(Some(post)) => {
                    *cursor = (rank + 1) % Class::SCHEDULE.len();
                    return Poll::Ready(Some(post));
                }
                Poll::Pending => open = true,
                Poll::Ready(None) => {}
            }
        }
        if open {
            Poll::Pending
        } else {
            Poll::Ready(None)
        }
    })
    .await
}

enum PeerEvent<T, R> {
    Post(Option<RetainedPost<T>>),
    Io(R),
}

/// Avoid registering idle FIFOs while either a post or I/O can make progress.
/// Before parking, poll all eligible FIFOs so a racing send either wins this
/// turn or wakes the task.
async fn next_event<T, R>(
    receivers: &mut [post_channel::Receiver<RetainedPost<T>>; Class::COUNT],
    eligible: [bool; Class::COUNT],
    cursor: &mut usize,
    accept_posts: bool,
    step: impl std::future::Future<Output = R>,
) -> PeerEvent<T, R> {
    if !accept_posts {
        return PeerEvent::Io(step.await);
    }
    tokio::pin!(step);
    std::future::poll_fn(|cx| {
        let first_queued = receivers
            .iter()
            .zip(eligible)
            .position(|(rx, allowed)| allowed && !rx.is_empty());
        if let Some(first) = first_queued {
            // The scan ruled out indices below first. Check the rest in
            // weighted order, registering no wakers on empty channels.
            for (rank, i) in post_poll_ranks(*cursor) {
                if i < first || !eligible[i] || (i > first && receivers[i].is_empty()) {
                    continue;
                }
                if let Poll::Ready(Some(post)) = receivers[i].poll_recv(cx) {
                    *cursor = (rank + 1) % Class::SCHEDULE.len();
                    return Poll::Ready(PeerEvent::Post(Some(post)));
                }
                // A snapshot does not guarantee readiness. In particular,
                // poll_recv can yield for Tokio's cooperative budget.
                break;
            }
        } else if let Poll::Ready(result) = step.as_mut().poll(cx) {
            return Poll::Ready(PeerEvent::Io(result));
        }
        let posts = std::pin::pin!(next_post(receivers, eligible, cursor));
        if let Poll::Ready(post) = posts.poll(cx) {
            return Poll::Ready(PeerEvent::Post(post));
        }
        if first_queued.is_some() {
            step.as_mut().poll(cx).map(PeerEvent::Io)
        } else {
            Poll::Pending
        }
    })
    .await
}

/// Deliver directly while the actor has space. Once a class encounters
/// backpressure, its worker owns that class's FIFO until the connection exits.
/// A blocked actor queue must neither stall the reader nor reorder deliveries.
fn dispatch_or_queue<T: Send + 'static>(
    actor: &mpsc::Sender<T>,
    overflow: &mut Option<mpsc::UnboundedSender<T>>,
    workers: &mut InboundDispatchWorkers,
    message: T,
) -> bool {
    use mpsc::error::TrySendError;
    if let Some(queue) = overflow {
        return queue.send(message).is_ok();
    }
    match actor.try_send(message) {
        Ok(()) => true,
        Err(TrySendError::Closed(_)) => false,
        Err(TrySendError::Full(message)) => {
            // Every queued message already owns its grant's count and bytes.
            let (tx, mut rx) = mpsc::unbounded_channel();
            let actor = actor.clone();
            workers.0.push(tokio::spawn(async move {
                // The first blocked message is older than everything in rx.
                if actor.send(message).await.is_err() {
                    return;
                }
                while let Some(message) = rx.recv().await {
                    if actor.send(message).await.is_err() {
                        break;
                    }
                }
            }));
            *overflow = Some(tx);
            true
        }
    }
}

async fn dispatch<T: Pload + ClassifyTopic>(
    mut message: PeerMessage<T>,
    senders: &PeerMessageSenders<T>,
    overflow: &mut [Option<mpsc::UnboundedSender<PeerMessage<T>>>; Class::COUNT],
    workers: &mut InboundDispatchWorkers,
) -> bool {
    let topic = message.payload.topic();
    let class = Class::ordinary_for_topic(topic);
    if message.granted_admission_class() != Some(class) {
        iroha_logger::error!(?class, "Granted semantic dispatch ownership mismatch");
        return false;
    }
    let priority = message.payload.priority();
    // A granted message already holds dispatch bytes and count. This path
    // checks the topic cap and attaches the connection's delivery-drain guard.
    match senders
        .transfer_before_send(&mut message, topic, priority, false)
        .await
    {
        InboundDispatchAdmission::Admitted => {}
        InboundDispatchAdmission::OverTopicCap { cap } => {
            iroha_logger::error!(
                ?class,
                cap,
                "Granted semantic dispatch exceeded its topic cap"
            );
            return false;
        }
        InboundDispatchAdmission::ByteBudgetFull => {
            iroha_logger::error!(
                ?class,
                "Granted semantic dispatch violated admitted geometry"
            );
            return false;
        }
    }
    let actor = match class {
        Class::Safety => &senders.safety,
        Class::Lane => &senders.high,
        Class::Payload => &senders.payload,
        Class::BlockSync => &senders.block_sync,
        Class::Control => &senders.control,
        Class::Low => &senders.low,
    };
    dispatch_or_queue(actor, &mut overflow[class.index()], workers, message)
}

/// Keep a single wait armed throughout the established stream. The owner
/// only publishes true. Closing without a stop request leaves the peer live.
async fn wait_for_termination(mut receiver: watch::Receiver<bool>) {
    // A stop request must still win the biased select when I/O has exhausted
    // its cooperative budget. Only the stop check is exempt from that budget.
    if tokio::task::unconstrained(receiver.wait_for(|stop| *stop))
        .await
        .is_err()
    {
        std::future::pending::<()>().await;
    }
}

pub(super) async fn run<T: Pload + ClassifyTopic, E: Enc, P: Entrypoint<E>>(
    args: RunPeerArgs<T, P>,
) {
    let RunPeerArgs {
        peer,
        service_message_sender,
        idle_timeout,
        authentication_deadline,
        inbound_auth_completion,
        post_capacity,
        outbound_frame_queue_limits,
        outbound_post_byte_budgets,
        inbound_frame_byte_budgets,
        max_frame_bytes,
        quic_datagrams_enabled,
        quic_datagram_max_payload_bytes,
    } = args;
    let conn_id = peer.connection_id();
    let mut termination_guard =
        PeerTaskTerminationGuard::new(service_message_sender.clone(), conn_id);
    async {
            // Try to do handshake process
            let hs_start = Instant::now();
            let handshake_result = authentication_deadline
                .run(None, peer.handshake())
                .await;
            let ready_peer = match handshake_result {
                Ok(Ok(ready)) => {
                    let ms = u64::try_from(hs_start.elapsed().as_millis()).unwrap_or(u64::MAX);
                    observe_handshake_ms(ms);
                    ready
                }
                Ok(Err(error)) => {
                    if inbound_auth_completion.is_some() {
                        warn_sampled!(?error, "Failure during inbound handshake.");
                    } else {
                        iroha_logger::warn!(?error, "Failure during outbound handshake.");
                    }
                    HANDSHAKE_FAILURES.fetch_add(1, Ordering::Relaxed);
                    match error {
                        Error::HandshakeBadPreface => { HSE_PREFACE.fetch_add(1, Ordering::Relaxed); },
                        Error::Keys(_)
                        | Error::HandshakePeerMismatch { .. }
                        | Error::HandshakeNodeAlgorithmMismatch { .. }
                        | Error::HandshakeSoranetDelegation(_) => {
                            HSE_VERIFY.fetch_add(1, Ordering::Relaxed);
                        },
                        Error::SymmetricEncryption(_) => { HSE_DECRYPT.fetch_add(1, Ordering::Relaxed); },
                        Error::NoritoCodec(_) => { HSE_CODEC.fetch_add(1, Ordering::Relaxed); },
                        Error::Io(_) => { HSE_IO.fetch_add(1, Ordering::Relaxed); },
                        _ => { HSE_OTHER.fetch_add(1, Ordering::Relaxed); },
                    }
                    return;
                },
                Err(_) => {
                    if inbound_auth_completion.is_some() {
                        warn_sampled!(?authentication_deadline, "Inbound peer exhausted its authentication deadline");
                    } else {
                        iroha_logger::warn!(?authentication_deadline, "Outbound peer exhausted its authentication deadline");
                    }
                    HANDSHAKE_FAILURES.fetch_add(1, Ordering::Relaxed);
                    HSE_TIMEOUT.fetch_add(1, Ordering::Relaxed);
                    return;
                }
            };
        let (termination_sender, mut termination_receiver) = watch::channel(false);
        let (reader_sender, reader_receiver) = oneshot::channel();
        let candidate = Authenticated {
            peer: ready_peer.peer.clone(), connection_id: ready_peer.connection.id,
            session: ready_peer.cryptographer.session_binding,
            relay_role: ready_peer.relay_role,
            cancel: termination_sender.clone(), reply: reader_sender,
        };
        termination_guard.set_peer(ready_peer.peer.clone());
        let permission = authentication_deadline.run(None, async {
            tokio::select! {
                biased;
                () = super::super::tenure::cancelled(&mut termination_receiver) => None,
                permission = async {
                    service_message_sender.send(ServiceMessage::Authenticated(candidate)).await.ok()?;
                    reader_receiver.await.ok()
                } => permission,
            }
        }).await;
        let Ok(Some(permit)) = permission else { return; };
        let termination_guard = &mut termination_guard;
        // The boxed operation owns Ready (including both I/O halves) before it
        // can bind a source. Its field drops before the exclusive reader permit,
        // including cancellation before the operation's first poll.
        permit.run(async move {
        if *termination_receiver.borrow_and_update() { return; }
        let Ready {
            network_id, local_peer_id, peer: peer_id,
            connection: Connection { read, write, read_low, write_low, quic, transport_binding,
                #[cfg(feature="quic")] quic_datagrams, id: connection_id, .. },
            cryptographer, relay_role, scion_supported, trust_gossip,
        } = ready_peer;
        // QUIC is rejected by shipping configuration before transport creation.
        // An unexpected alternate stream cannot bypass mandatory credit records.
        #[cfg(feature="quic")]
        let has_datagrams = quic_datagrams.is_some();
        #[cfg(not(feature="quic"))]
        let has_datagrams = false;
        if read_low.is_some() || write_low.is_some() || quic.is_some() || has_datagrams || quic_datagrams_enabled {
            iroha_logger::error!("Unsupported transport bypassed mandatory credit admission"); return;
        }
        let _ = quic_datagram_max_payload_bytes;
        let Some(transport_binding) = transport_binding else {
            iroha_logger::error!("Authenticated credit transport lacks channel binding"); return;
        };
        let pool = match inbound_frame_byte_budgets.admitted_receive_credit_pool() {
            Ok(pool) => pool, Err(error) => { iroha_logger::error!(?error, "Missing admitted credit geometry"); return; }
        };
        let source = match pool.bind(peer_id.id()) {
            Ok(source) => source, Err(error) => { iroha_logger::warn!(?error, "PeerId credit tenure is still owned or geometry is exhausted"); return; }
        };
        let disambiguator = cryptographer.disambiguator;
        // Both halves are owned by exchange. Timeout/cancellation closes them
        // before the source ledger/control lease is reclaimed. The original
        // authentication deadline covers identity AND geometry, without reset.
        let geometry = authentication_deadline.run(None, negotiation::exchange(
            negotiation::OwnedTransport { read, write, source }, &cryptographer,
            &network_id, &local_peer_id, peer_id.id(), transport_binding,
        ));
        let negotiated = tokio::select! {
            biased;
            () = super::super::tenure::cancelled(&mut termination_receiver) => { return; }
            result = geometry => match result {
                Ok(Ok(negotiated)) => negotiated,
                Ok(Err(error)) => { iroha_logger::warn!(?error, "Mandatory receive-credit geometry exchange failed"); HANDSHAKE_FAILURES.fetch_add(1, Ordering::Relaxed); return; }
                Err(error) => { iroha_logger::warn!(?error, "Mandatory receive-credit geometry deadline expired"); HANDSHAKE_FAILURES.fetch_add(1, Ordering::Relaxed); return; }
            }
        };
        if let Some(completion) = inbound_auth_completion
            && !completion.complete() { iroha_logger::warn!("Inbound credit authentication ownership expired"); return; }
        let post_source=match outbound_post_byte_budgets.semantic().and_then(|pool|pool.bind(peer_id.id())) {
            Ok(source)=>source,Err(error)=>{iroha_logger::error!(?error,"missing admitted semantic post source");return;}
        };
        let (senders, mut post_receivers) = handles::class_channels(post_capacity);

        let (peer_message_sender, peer_message_receiver) = oneshot::channel();
        let delivery_drain = Arc::new(InboundDeliveryDrain::new());
        termination_guard.set_delivery_drain(Arc::clone(&delivery_drain));
        let ready_peer_handle = handles::PeerHandle {
            senders, termination_sender, post_admission:post_admission::Admission::Granted(post_source),
        };
        let handoff = async {
            service_message_sender.send(ServiceMessage::Connected(Connected {
            connection_id, peer: peer_id.clone(), ready_peer_handle, peer_message_sender,
            delivery_drain: Arc::clone(&delivery_drain), disambiguator, relay_role, scion_supported, trust_gossip,
        })).await.ok()?;
            peer_message_receiver.await.ok()
        };
        let handoff = authentication_deadline.run(None, handoff);
        let peer_message_senders = tokio::select! {
            biased;
            () = super::super::tenure::cancelled(&mut termination_receiver) => { return; }
            result = handoff => match result {
                Ok(Some(senders)) => senders,
                _ => return,
            }
        };
        let negotiation::Negotiated { transport, binding, outbound_maximum } = negotiated;
        let mut stream = match CreditStream::new(
        transport,
        binding,
        cryptographer,
        peer_id,
        connection_id,
        super::super::receive_credit::stream::CreditStreamConfig { caps: peer_message_senders.topic_frame_caps, maximum: outbound_maximum, limits: outbound_frame_queue_limits, idle_timeout },
    ) {
            Ok(stream) => stream, Err(error) => { iroha_logger::error!(?error, "Admitted credit writer geometry cannot be installed"); return; }
        };
        let _ = max_frame_bytes; // Geometry was capped before any listener/dialer started.
        let mut overflow = std::array::from_fn(|_| None);
        let ping_period = (idle_timeout / 2).max(Duration::from_nanos(1));
        let mut ping = tokio::time::interval_at(Instant::now() + ping_period, ping_period);
        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let idle = tokio::time::sleep(idle_timeout);
        tokio::pin!(idle);
        let mut cursor = 0;
        let mut post_burst = 0;
        let mut posts_open = true;
        let termination = wait_for_termination(termination_receiver);
        tokio::pin!(termination);
        loop {
            let eligible = Class::ALL.map(|class| stream.can_enqueue(class));
            let authenticated_before = stream.authenticated_records();
            tokio::select! {
                biased;
                () = &mut termination => break,
                () = &mut idle => { iroha_logger::debug!("Authenticated credit peer idle timeout"); break; }
                _ = ping.tick() => { if stream.request_ping().is_err() { break; } }
                event = next_event(
                    &mut post_receivers,
                    eligible,
                    &mut cursor,
                    posts_open && post_burst < Class::COUNT,
                    stream.step(),
                ) => match event {
                    PeerEvent::Post(Some(post)) => {
                        post_burst += 1;
                        if let Err((error, retained)) = stream.enqueue(post) {
                            // Closing the exact flush ACK leaves retry with the retained sender.
                            drop(retained);
                            iroha_logger::warn!(?error, "Admitted post failed canonical credit encoding");
                            break;
                        }
                    }
                    PeerEvent::Post(None) => posts_open = false,
                    PeerEvent::Io(Ok(message)) => {
                        post_burst = 0;
                        if stream.authenticated_records() != authenticated_before {
                            idle.as_mut().reset(Instant::now() + idle_timeout);
                        }
                        if let Some(message) = message
                            && !dispatch(message, &peer_message_senders, &mut overflow, &mut termination_guard.dispatch_workers).await
                        {
                            break;
                        }
                    }
                    PeerEvent::Io(Err(error)) => {
                        iroha_logger::warn!(?error, "Mandatory credit record stream failed");
                        break;
                    }
                },
            }
        }
        // Actual stream drops I/O before ledger. Delivered old-tenure messages
        // remain with workers and final consumers, sharing the strong PeerId owner.
        drop(stream);
        drop(post_receivers);
        drop(overflow);
        }).await;
    }.await;
    termination_guard.finish().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ClassifyAdmission;
    use crate::network::admission_class_tests::AdmissionFixture as Fixture;
    #[tokio::test]
    async fn established_stream_waits_for_a_stop_even_when_the_watch_closes() {
        use futures::FutureExt as _;

        let (_tx, rx) = watch::channel(true);
        assert!(wait_for_termination(rx).now_or_never().is_some());
        for stop in [false, true] {
            let (tx, rx) = watch::channel(false);
            let termination = wait_for_termination(rx);
            tokio::pin!(termination);
            assert!(termination.as_mut().now_or_never().is_none());
            tx.send(false).unwrap();
            assert!(termination.as_mut().now_or_never().is_none());
            tx.send(stop).unwrap();
            drop(tx);
            assert_eq!(termination.now_or_never().is_some(), stop);
        }
    }
    #[tokio::test]
    async fn overflow_is_lazy_and_preserves_fifo_while_other_classes_progress() {
        let (actor, mut inbox) = mpsc::channel(1);
        let (other, mut other_inbox) = mpsc::channel(1);
        let mut workers = InboundDispatchWorkers::default();
        let mut overflow = None;
        let mut other_overflow = None;
        assert!(dispatch_or_queue(&actor, &mut overflow, &mut workers, 1));
        assert!(overflow.is_none() && workers.0.is_empty());
        assert!(dispatch_or_queue(&actor, &mut overflow, &mut workers, 2));
        assert!(overflow.is_some());
        assert!(dispatch_or_queue(
            &other,
            &mut other_overflow,
            &mut workers,
            9
        ));
        assert_eq!(other_inbox.recv().await, Some(9));
        assert!(other_overflow.is_none());
        assert_eq!(inbox.recv().await, Some(1));
        // The actor has spare capacity again, but the older blocked item
        // still has precedence even if its worker has not been scheduled.
        assert!(dispatch_or_queue(&actor, &mut overflow, &mut workers, 3));
        assert_eq!(workers.0.len(), 1);
        drop(overflow);
        assert_eq!(inbox.recv().await, Some(2));
        assert_eq!(inbox.recv().await, Some(3));
        workers.shutdown().await.unwrap();
        drop(other_inbox);
        let mut workers = InboundDispatchWorkers::default();
        assert!(!dispatch_or_queue(
            &other,
            &mut other_overflow,
            &mut workers,
            10
        ));
        assert!(workers.0.is_empty());
    }

    fn post(payload: Fixture) -> RetainedPost<Fixture> {
        let bytes = SharedByteBudget::new(4096, 0).unwrap();
        RetainedPost::new(
            payload,
            OutboundPostOwnership::new(bytes.try_reserve(2048, false).unwrap(), None),
        )
    }

    #[tokio::test]
    async fn ready_post_uses_weighted_order_and_skips_ineligible_heads() {
        for start in 0..Class::SCHEDULE.len() {
            let (senders, mut receivers) = handles::class_channels(1);
            for payload in [Fixture::Safety(1), Fixture::Payload(2), Fixture::Low(3)] {
                let i = payload.admission_class().index();
                assert!(senders.classes[i].try_send(post(payload)).is_ok());
            }
            let mut eligible = [true; Class::COUNT];
            eligible[Class::Payload.index()] = false;
            let mut cursor = start;
            let rank = (start..Class::SCHEDULE.len())
                .chain(0..start)
                .find(|&rank| matches!(Class::SCHEDULE[rank], Class::Safety | Class::Low))
                .unwrap();
            let PeerEvent::Post(Some(next)) = next_event(
                &mut receivers,
                eligible,
                &mut cursor,
                true,
                std::future::ready(()),
            )
            .await
            else {
                panic!("a ready post must win before I/O");
            };
            assert_eq!(next.message.admission_class(), Class::SCHEDULE[rank]);
            assert_eq!(cursor, (rank + 1) % Class::SCHEDULE.len());
            assert_eq!(receivers[Class::Payload.index()].len(), 1);
        }
    }

    #[tokio::test]
    async fn post_arriving_during_a_pending_io_poll_cannot_lose_its_wakeup() {
        let (senders, mut receivers) = handles::class_channels(1);
        let mut cursor = 0;
        let step = std::future::poll_fn(|_| {
            assert!(
                senders.classes[Class::Safety.index()]
                    .try_send(post(Fixture::Safety(1)))
                    .is_ok()
            );
            Poll::<()>::Pending
        });
        let event = next_event(
            &mut receivers,
            [true; Class::COUNT],
            &mut cursor,
            true,
            step,
        )
        .await;
        assert!(matches!(event, PeerEvent::Post(Some(_))));
        assert_eq!(cursor, 1);
    }

    #[tokio::test]
    async fn ready_io_respects_post_priority_eligibility_and_the_burst_limit() {
        use std::future::ready;
        let (senders, mut receivers) = handles::class_channels(1);
        let mut cursor = 0;
        let mut eligible = [true; Class::COUNT];
        let i = Class::Safety.index();
        assert!(
            senders.classes[i]
                .try_send(post(Fixture::Safety(2)))
                .is_ok()
        );
        drop(senders);
        // Both a full class and the burst limit must leave the accepted
        // post intact even after its last sender has gone away.
        eligible[i] = false;
        for accept in [true, false] {
            assert!(matches!(
                next_event(&mut receivers, eligible, &mut cursor, accept, ready(42)).await,
                PeerEvent::Io(42)
            ));
            eligible[i] = true;
            assert_eq!(cursor, 0);
        }
        assert!(matches!(
            next_event(&mut receivers, eligible, &mut cursor, true, ready(42)).await,
            PeerEvent::Post(Some(_))
        ));
        assert_eq!(cursor, 1);
        assert!(matches!(
            next_event(
                &mut receivers,
                eligible,
                &mut cursor,
                true,
                std::future::pending::<()>()
            )
            .await,
            PeerEvent::Post(None)
        ));
    }

    #[tokio::test]
    async fn simultaneous_wake_rechecks_posts_before_a_ready_socket() {
        use futures::FutureExt as _;
        let (senders, mut receivers) = handles::class_channels(1);
        let mut cursor = 0;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let event = next_event(&mut receivers, [true; Class::COUNT], &mut cursor, true, rx);
        tokio::pin!(event);
        assert!(event.as_mut().now_or_never().is_none());
        tx.send(()).unwrap();
        assert!(
            senders.classes[Class::Safety.index()]
                .try_send(post(Fixture::Safety(3)))
                .is_ok()
        );
        assert!(matches!(event.await, PeerEvent::Post(Some(_))));
    }

    #[test]
    fn idle_post_poll_visits_each_fifo_once_at_its_first_weighted_rank() {
        for cursor in 0..Class::SCHEDULE.len() {
            let ranks: Vec<_> = post_poll_ranks(cursor).collect();
            assert_eq!(ranks.len(), Class::COUNT);
            for class in Class::ALL {
                let first = (cursor..Class::SCHEDULE.len())
                    .chain(0..cursor)
                    .find(|&rank| Class::SCHEDULE[rank] == class)
                    .unwrap();
                assert!(ranks.contains(&(first, class.index())));
            }
        }
    }

    #[tokio::test]
    async fn saturated_post_poll_preserves_every_weighted_rank() {
        let (senders, mut receivers) = handles::class_channels(2);
        for class in Class::SCHEDULE {
            let i = class.index();
            assert!(
                senders.classes[i]
                    .try_send(post(Fixture::all()[i].clone()))
                    .is_ok()
            );
        }
        drop(senders);
        let mut cursor = 0;
        for class in Class::SCHEDULE {
            let next = next_post(&mut receivers, [true; Class::COUNT], &mut cursor)
                .await
                .unwrap();
            assert_eq!(next.message.admission_class(), class);
        }
        assert_eq!(cursor, 0);
    }

    #[test]
    fn idle_fifos_only_register_for_wakeups_when_the_peer_must_park() {
        use std::{
            sync::{
                Arc,
                atomic::{AtomicBool, Ordering},
            },
            task::{Context, Wake, Waker},
        };

        struct Woken(AtomicBool);
        impl Wake for Woken {
            fn wake(self: Arc<Self>) {
                self.0.store(true, Ordering::Relaxed);
            }
        }

        let (senders, mut receivers) = handles::class_channels(1);
        let mut cursor = 0;
        let woken = Arc::new(Woken(AtomicBool::new(false)));
        let waker = Waker::from(woken.clone());
        let mut cx = Context::from_waker(&waker);
        // Low comes last. Consuming it must leave no stale waiters on
        // earlier empty FIFOs, even if they become ready immediately.
        assert!(
            senders.classes[Class::Low.index()]
                .try_send(post(Fixture::Low(1)))
                .is_ok()
        );
        {
            let mut ready = std::pin::pin!(next_event(
                &mut receivers,
                [true; Class::COUNT],
                &mut cursor,
                true,
                std::future::ready(()),
            ));
            assert!(matches!(
                ready.as_mut().poll(&mut cx),
                Poll::Ready(PeerEvent::Post(Some(_)))
            ));
        }
        let sender = &senders.classes[Class::Safety.index()];
        assert!(sender.try_send(post(Fixture::Safety(1))).is_ok());
        assert!(!woken.0.load(Ordering::Relaxed));
        receivers[Class::Safety.index()].try_recv().unwrap();

        // An idle poll still registers and rechecks Safety from rank one.
        cursor = 1;
        let mut waiting =
            std::pin::pin!(next_post(&mut receivers, [true; Class::COUNT], &mut cursor));
        assert!(waiting.as_mut().poll(&mut cx).is_pending());
        assert!(sender.try_send(post(Fixture::Safety(1))).is_ok());
        assert!(woken.0.load(Ordering::Relaxed));
        assert!(matches!(
            waiting.as_mut().poll(&mut cx),
            Poll::Ready(Some(_))
        ));
    }

    #[tokio::test]
    async fn semantic_post_poll_skips_ungranted_bulk_and_preserves_fifo_and_eventual_service() {
        use futures::FutureExt as _;

        let (senders, mut receivers) = handles::class_channels(2);
        for value in Fixture::all() {
            assert!(
                senders.classes[value.admission_class().index()]
                    .try_send(post(value))
                    .is_ok(),
                "bounded fixture post"
            );
        }
        assert!(
            senders.classes[Class::Payload.index()]
                .try_send(post(Fixture::Payload(19)))
                .is_ok(),
            "second bounded fixture post"
        );
        drop(senders);
        let mut eligible = [true; Class::COUNT];
        eligible[Class::Payload.index()] = false;
        let mut cursor = Class::Payload.index();
        let mut observed = Vec::new();
        for _ in 0..Class::COUNT - 1 {
            let value = next_post(&mut receivers, eligible, &mut cursor)
                .await
                .unwrap();
            observed.push(value.message.admission_class());
        }
        let mut expected: Vec<_> = Class::ALL
            .into_iter()
            .filter(|class| *class != Class::Payload)
            .collect();
        observed.sort();
        expected.sort();
        assert_eq!(observed, expected);
        assert_eq!(
            receivers[Class::Payload.index()].len(),
            2,
            "ungranted FIFO was never popped"
        );
        assert!(
            next_post(&mut receivers, eligible, &mut cursor)
                .now_or_never()
                .is_none(),
            "closed FIFO still owns posts waiting for writer space"
        );
        eligible[Class::Payload.index()] = true;
        for ordinal in [3, 19] {
            let value = next_post(&mut receivers, eligible, &mut cursor)
                .await
                .unwrap();
            assert!(matches!(value.message, Fixture::Payload(actual) if actual == ordinal));
        }
        assert!(
            next_post(&mut receivers, eligible, &mut cursor)
                .await
                .is_none()
        );
    }
}
