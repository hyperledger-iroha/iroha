//! Authenticated heartbeat budgets and ordered credit controls.
use super::super::tests::{crypto, peer, pool, pool_with_maximum, post, used};
use super::*;
use crate::network::admission_class_tests::AdmissionFixture;
use crate::network::message::Topic;
use iroha_crypto::encryption::ChaCha20Poly1305;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

type HealthStream = CreditStream<ChaCha20Poly1305, AdmissionFixture>;
const IDLE: Duration = Duration::from_secs(20);

struct Fixture {
    stream: HealthStream,
    remote: DuplexStream,
}
impl Fixture {
    fn new() -> Self {
        Self::with_pool(&pool(3))
    }

    fn with_pool(pool: &Arc<Pool>) -> Self {
        // The seven-byte duplex test separately exercises cancellation and partial I/O.
        let (wire, socket) = tokio::io::duplex(4096);
        Self {
            stream: Self::endpoint(pool, socket, 80, 81),
            remote: wire,
        }
    }

    fn endpoint<T: Pload + ClassifyTopic>(
        pool: &Arc<Pool>,
        socket: DuplexStream,
        local: u8,
        remote: u8,
    ) -> CreditStream<ChaCha20Poly1305, T> {
        let local = peer(local);
        let remote = peer(remote);
        let cipher = crypto();
        let binding = Binding::verified(
            &test_network_id("heartbeat probe ownership"),
            local.id(),
            remote.id(),
            cipher.session_binding,
            [83; 32],
            pool.geometry,
            pool.geometry,
        )
        .unwrap();
        let (read, write) = tokio::io::split(socket);
        CreditStream::new(
            negotiation::OwnedTransport {
                read: Box::new(read),
                write: Box::new(write),
                source: pool.bind(remote.id()).unwrap(),
            },
            binding,
            cipher,
            remote,
            200,
            CreditStreamConfig {
                caps: crate::network::TopicFrameCaps::uniform(pool.max_plaintext[0]),
                maximum: pool.max_plaintext,
                limits: OutboundFrameQueueLimits::new_with_progress_reserve(
                    pool.frames.high.max_bytes,
                    pool.frames.low.max_bytes,
                    pool.frames.progress_reserve_bytes_per_peer,
                    32,
                    32,
                ),
                idle_timeout: IDLE,
            },
        )
        .unwrap()
    }

    async fn deliver(&mut self, header: Header) -> Result<(), Error> {
        let (encoded, ciphertext) = record::seal(&self.stream.crypto, &header, &[]).unwrap();
        self.remote
            .write_all(&(u32::try_from(encoded.len()).unwrap()).to_be_bytes())
            .await
            .unwrap();
        self.remote.write_all(&encoded).await.unwrap();
        self.remote.write_all(&ciphertext).await.unwrap();
        let before = self.stream.authenticated_records();
        tokio::time::timeout(Duration::from_secs(3), async {
            while self.stream.authenticated_records() == before {
                assert!(
                    self.stream.step().await?.is_none(),
                    "controls are never application data"
                );
            }
            Ok(())
        })
        .await
        .expect("fixed authenticated record must complete")
    }

    async fn flush_health(&mut self) -> Header {
        tokio::time::timeout(Duration::from_secs(3), async {
            while self.stream.writing.is_some()
                || self.stream.pong.is_some()
                || self.stream.ping.as_ref().is_some_and(|(_, sent)| !*sent)
            {
                assert!(self.stream.step().await.unwrap().is_none());
            }
        })
        .await
        .expect("one fixed health writer must flush");
        self.read_control_record().await
    }

    async fn read_control_record(&mut self) -> Header {
        let length = usize::try_from(self.remote.read_u32().await.unwrap()).unwrap();
        assert!(length <= record::HEADER_CAP);
        let mut encoded = vec![0; length];
        self.remote.read_exact(&mut encoded).await.unwrap();
        let mut ciphertext = vec![0; record::encrypted_len::<ChaCha20Poly1305>(0).unwrap()];
        self.remote.read_exact(&mut ciphertext).await.unwrap();
        assert!(
            record::open(&self.stream.crypto, &encoded, &mut ciphertext)
                .unwrap()
                .is_empty()
        );
        Header::decode(&encoded).unwrap()
    }

    async fn local_probe(&mut self) -> Header {
        self.stream.request_ping().unwrap();
        let header = self.flush_health().await;
        assert_eq!(header.kind().unwrap(), Kind::Ping);
        assert!(self.stream.probe_pending());
        header
    }
}

#[test]
fn both_credit_windows_fit_the_precharged_control_cells() {
    let slots = CLASS_COUNT * CREDIT_WINDOW;
    let fixed = size_of::<HealthStream>()
        + slots * (size_of::<PendingRequest>() + size_of::<Queued<AdmissionFixture>>())
        + RETAINED_RECEIVE_BYTES
        + 2 * ENVELOPE_BYTES;
    assert!(fixed <= CONTROL_BYTES, "fixed credit storage: {fixed}");
    assert_eq!(
        size_of::<Queued<AdmissionFixture>>(),
        size_of::<Queued<[u8; 65536]>>()
    );
}

#[tokio::test]
async fn enqueue_reuses_the_post_count_and_checks_grant_limits_before_encoding() {
    let mut f = Fixture::new();
    let (handle, mut receivers) = handles::test_peer_handle(1);
    let payload = AdmissionFixture::Low(7);
    let inner = norito::encode_canonical(&payload).unwrap().len();
    let outer = run::materialized_data_message_wire_len(payload.clone()).unwrap();
    assert_ne!(inner, outer);
    handle.post(payload).unwrap();
    let i = Class::Low.index();
    let retained = receivers.classes[i].try_recv().unwrap();
    assert_eq!(retained.payload_frame_len, inner);
    let post_admission::Admission::Synthetic { low, .. } = &handle.post_admission else {
        unreachable!()
    };
    assert_eq!(
        low.retained_total(),
        crate::frame_queue_charge(outer).unwrap()
    );

    f.stream.maximum[i] = inner - 1;
    let (error, retained) = f.stream.enqueue(retained).unwrap_err();
    assert!(matches!(error, Error::FrameTooLarge));
    f.stream.maximum[i] = inner;
    f.stream.caps = crate::network::TopicFrameCaps::uniform(inner - 1);
    let (error, mut retained) = f.stream.enqueue(retained).unwrap_err();
    assert!(matches!(error, Error::InboundTopicCapExceeded));

    // A stale count must be caught by the actual write. Recounting in
    // enqueue would silently replace this count and accept the post.
    f.stream.caps = crate::network::TopicFrameCaps::uniform(inner);
    retained.payload_frame_len -= 1;
    let (error, mut retained) = f.stream.enqueue(retained).unwrap_err();
    assert!(matches!(error, Error::Format));
    retained.payload_frame_len = inner;
    assert!(f.stream.enqueue(retained).is_ok());
    assert!(f.stream.step().await.unwrap().is_none());
    let request = f.read_control_record().await;
    assert_eq!(request.sequence, 1);
    assert_eq!(request.plaintext, inner as u64);
}

#[test]
fn credit_length_keeps_the_global_encrypted_frame_limit() {
    let max = crate::MAX_ENCRYPTED_FRAME_BYTES;
    let plaintext = crate::frame_plaintext_cap(max);
    assert!(run::check_receive_credit_len::<ChaCha20Poly1305>(plaintext, max).is_ok());
    assert!(matches!(
        run::check_receive_credit_len::<ChaCha20Poly1305>(plaintext + 1, max),
        Err(Error::FrameTooLarge)
    ));
    assert!(matches!(
        run::check_receive_credit_len::<ChaCha20Poly1305>(1, usize::MAX),
        Err(Error::FrameTooLarge)
    ));
}

#[tokio::test(start_paused = true)]
async fn only_authenticated_low_grants_train_the_path_hint() {
    let mut f = Fixture::new();
    for (payload, millis, expected) in [
        (AdmissionFixture::Low(1), 80, false),
        (AdmissionFixture::Safety(1), 80, false),
        (AdmissionFixture::Low(2), 80, true),
        (AdmissionFixture::Safety(2), 1, true),
        (AdmissionFixture::Low(3), 1, false),
    ] {
        let (item, mut ack) = post(payload);
        assert!(f.stream.enqueue(item).is_ok());
        assert!(f.stream.step().await.unwrap().is_none());
        let request = f.read_control_record().await;
        tokio::time::advance(Duration::from_millis(millis)).await;
        f.deliver(request.with_kind(Kind::Grant)).await.unwrap();
        assert_eq!(
            f.stream.path_delay.path() == record::GossipPath::Delayed,
            expected
        );
        assert!(ack.try_recv().is_err());
        assert!(f.stream.step().await.unwrap().is_none());
        ack.try_recv().unwrap();
        let length = f.remote.read_u32().await.unwrap() as usize;
        let body = record::encrypted_len::<ChaCha20Poly1305>(request.plaintext as usize).unwrap();
        f.remote
            .read_exact(&mut vec![0; length + body])
            .await
            .unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn full_window_can_train_on_a_new_exchange_but_not_overlapping_waits() {
    let mut f = Fixture::new();
    let mut requests = VecDeque::new();
    for _ in 0..CREDIT_WINDOW {
        let (item, _ack) = post(AdmissionFixture::Low(1));
        assert!(f.stream.enqueue(item).is_ok());
        assert!(f.stream.step().await.unwrap().is_none());
        requests.push_back(f.read_control_record().await);
    }
    tokio::time::advance(Duration::from_millis(80)).await;
    let first = requests.pop_front().unwrap();
    f.deliver(first.with_kind(Kind::Grant)).await.unwrap();
    assert!(f.stream.step().await.unwrap().is_none());
    let length = f.remote.read_u32().await.unwrap() as usize;
    let body = record::encrypted_len::<ChaCha20Poly1305>(first.plaintext as usize).unwrap();
    f.remote
        .read_exact(&mut vec![0; length + body])
        .await
        .unwrap();

    // Refill the one available slot before the remaining grants arrive.
    let (item, _ack) = post(AdmissionFixture::Low(2));
    assert!(f.stream.enqueue(item).is_ok());
    assert!(f.stream.step().await.unwrap().is_none());
    let next = f.read_control_record().await;
    assert_eq!(next.sequence, CREDIT_WINDOW as u64 + 1);
    for request in requests {
        let grant = request.with_kind(Kind::Grant);
        let (header, mut body) = record::seal(&f.stream.crypto, &grant, &[]).unwrap();
        f.stream.receive_sealed(grant, &header, &mut body).unwrap();
    }
    assert_eq!(f.stream.path_delay.path(), record::GossipPath::Unknown);
    tokio::time::advance(Duration::from_millis(80)).await;
    let grant = next.with_kind(Kind::Grant);
    let (header, mut body) = record::seal(&f.stream.crypto, &grant, &[]).unwrap();
    f.stream.receive_sealed(grant, &header, &mut body).unwrap();
    assert_eq!(f.stream.path_delay.path(), record::GossipPath::Delayed);
    assert!(!f.stream.can_enqueue(Class::Low));
}

#[tokio::test(start_paused = true)]
async fn one_writer_partition_serves_a_window_in_order_and_acks_only_after_flush() {
    let pool = pool_with_maximum(CREDIT_WINDOW * Class::ORDINARY_HIGH.len(), 8192);
    let mut f = Fixture::with_pool(&pool);
    let mut issuer = Ledger::new(pool.bind(peer(80).id()).unwrap());
    let class = Class::Payload;
    let i = class.index();
    let mut acks = Vec::new();
    for n in 0..CREDIT_WINDOW {
        let (item, ack) = post(AdmissionFixture::Payload(u8::try_from(n).unwrap()));
        assert!(f.stream.enqueue(item).is_ok());
        acks.push(ack);
    }
    assert!(!f.stream.can_enqueue(class));
    assert!(f.stream.can_enqueue(Class::Safety));
    let (extra, _ack) = post(AdmissionFixture::Payload(99));
    let (_, refused) = f.stream.enqueue(extra).unwrap_err();
    assert!(matches!(
        refused.into_inner(),
        AdmissionFixture::Payload(99)
    ));
    let mut requests = Vec::new();
    for n in 1..=CREDIT_WINDOW {
        assert!(f.stream.step().await.unwrap().is_none());
        let header = f.read_control_record().await;
        assert_eq!(header.kind().unwrap(), Kind::Request);
        assert_eq!(header.sequence, n as u64);
        requests.push(header);
    }
    // The remote can reserve every request before even the first Data write.
    for request in &requests {
        issuer.request(*request).unwrap();
        let grant = issuer.next_grant().unwrap().unwrap();
        assert_eq!(grant, request.with_kind(Kind::Grant));
        let (encoded, mut ciphertext) = record::seal(&f.stream.crypto, &grant, &[]).unwrap();
        f.stream
            .receive_sealed(grant, &encoded, &mut ciphertext)
            .unwrap();
    }
    let mut allocation = None;
    for (n, header) in requests.iter().enumerate() {
        let charge = 2 * usize::try_from(header.plaintext).unwrap() + ENVELOPE_BYTES;
        assert_eq!(f.stream.send_bytes[i].retained_total(), charge);
        let Body::Prepared(record, _) = &f.stream.queued[i][0].body else {
            panic!("queue head should own the writer partition");
        };
        let ptr = record.bytes().as_ptr();
        assert_eq!(*allocation.get_or_insert(ptr), ptr);
        assert!(
            f.stream.queued[i]
                .iter()
                .skip(1)
                .all(|p| matches!(p.body, Body::Retained(_)))
        );
        f.stream.schedule(false).unwrap();
        assert_eq!(f.stream.can_enqueue(class), n > 0);
        assert!(acks[n].try_recv().is_err());
        assert!(f.stream.step().await.unwrap().is_none());
        acks[n].try_recv().unwrap();
        let mut encoded = vec![0; f.remote.read_u32().await.unwrap() as usize];
        f.remote.read_exact(&mut encoded).await.unwrap();
        let data = Header::decode(&encoded).unwrap();
        assert_eq!(data, header.with_kind(Kind::Data));
        let grant = issuer.consume(&data).unwrap();
        let mut body = vec![0; record::encrypted_len::<ChaCha20Poly1305>(grant.plaintext).unwrap()];
        f.remote.read_exact(&mut body).await.unwrap();
        let mut expected = Vec::new();
        run::receive_credit_encode(
            &AdmissionFixture::Payload(u8::try_from(n).unwrap()),
            &mut expected,
        )
        .unwrap();
        assert_eq!(
            record::open(&f.stream.crypto, &encoded, &mut body).unwrap(),
            expected
        );
    }
    assert_eq!(f.stream.send_bytes[i].retained_total(), 0);
    assert_eq!(used(&pool.frames.high), 0);
    assert!(f.stream.can_enqueue(class));
}

#[tokio::test(start_paused = true)]
async fn out_of_order_grant_fences_the_whole_window_without_acknowledging_posts() {
    let mut f = Fixture::new();
    let mut acks = Vec::new();
    for n in 1..=2 {
        let (item, ack) = post(AdmissionFixture::Payload(n));
        assert!(f.stream.enqueue(item).is_ok());
        acks.push(ack);
        f.stream.step().await.unwrap();
    }
    let first = f.read_control_record().await;
    let second = f.read_control_record().await;
    assert_eq!(second.sequence, first.sequence + 1);
    assert!(f.deliver(second.with_kind(Kind::Grant)).await.is_err());
    assert!(f.stream.failed);
    assert_eq!(f.stream.authenticated_records(), 0);
    drop(f);
    for ack in acks {
        assert!(ack.await.is_err());
    }
}

#[tokio::test(start_paused = true)]
async fn correlated_pong_retires_local_probe_with_empty_remote_ping_budget() {
    let mut fixture = Fixture::new();
    for sequence in 1..=2 {
        let ping = Header::ping(fixture.stream.binding.incoming, sequence).unwrap();
        fixture.deliver(ping).await.unwrap();
        assert_eq!(fixture.flush_health().await, ping.with_kind(Kind::Pong));
    }
    let ping = fixture.local_probe().await;
    fixture.deliver(ping.with_kind(Kind::Pong)).await.unwrap();
    assert!(!fixture.stream.probe_pending());
    assert_eq!(fixture.stream.next_ping, 2);
    assert_eq!(fixture.stream.authenticated_records(), 3);
    // Retiring a local response never mints remote request credit either.
    let excess = Header::ping(fixture.stream.binding.incoming, 3).unwrap();
    assert!(fixture.deliver(excess).await.is_err());
    assert!(fixture.stream.failed);
    assert_eq!(fixture.stream.authenticated_records(), 3);
}

#[tokio::test(start_paused = true)]
async fn ready_credit_requests_alternate_with_buffered_reads() {
    let mut f = Fixture::new();
    for n in 1..=2 {
        let (item, _ack) = post(AdmissionFixture::Low(n));
        assert!(f.stream.enqueue(item).is_ok());
        let request =
            Header::request(f.stream.binding.incoming, Class::Lane, n.into(), 200).unwrap();
        let wire = record::seal_record(&f.stream.crypto, &request, &[]).unwrap();
        f.remote.write_all(&wire).await.unwrap();
    }

    // Both directions are ready throughout. The second Request is already
    // scheduled when the first read wins and must make progress next.
    for n in 1..=2 {
        assert!(f.stream.step().await.unwrap().is_none());
        assert_eq!(f.stream.authenticated_records(), n - 1);
        assert!(f.stream.writing.is_none());
        let request = f.read_control_record().await;
        assert_eq!(request.kind().unwrap(), Kind::Request);
        assert_eq!(request.sequence, n);
        assert!(f.stream.step().await.unwrap().is_none());
        assert_eq!(f.stream.authenticated_records(), n);
        assert!(f.stream.writing.is_some());
    }
    assert!(f.stream.step().await.unwrap().is_none());
    let grant = f.read_control_record().await;
    assert_eq!(grant.kind().unwrap(), Kind::Grant);
    assert_eq!(grant.sequence, 1);
}

#[tokio::test(start_paused = true)]
async fn a_blocked_partial_write_does_not_stall_inbound_credit() {
    let (mut socket, remote) = tokio::io::duplex(256);
    socket.write_all(&[0; 249]).await.unwrap();
    let stream = Fixture::endpoint(&pool(3), socket, 80, 81);
    let mut f = Fixture { stream, remote };
    let (item, _ack) = post(AdmissionFixture::Low(1));
    assert!(f.stream.enqueue(item).is_ok());
    assert!(f.stream.step().await.unwrap().is_none());
    assert_eq!(f.stream.writing.as_ref().unwrap().offset, 7);
    for n in 1..=2 {
        let request = Header::request(f.stream.binding.incoming, Class::Lane, n, 200).unwrap();
        f.deliver(request).await.unwrap();
        assert_eq!(f.stream.writing.as_ref().unwrap().offset, 7);
    }
    f.remote.read_exact(&mut [0; 249]).await.unwrap();
    assert!(f.stream.step().await.unwrap().is_none());
    let request = f.read_control_record().await;
    assert_eq!(request.kind().unwrap(), Kind::Request);
    assert_eq!(request.sequence, 1);
}

#[tokio::test(start_paused = true)]
async fn idle_writer_preserves_rank_and_resumes_for_a_grant_with_a_probe_in_flight() {
    let mut fixture = Fixture::new();
    let ping = fixture.local_probe().await;
    let stream = &mut fixture.stream;
    let cursor = stream.cursor;
    stream.schedule(false).unwrap();
    assert!(stream.writing.is_none());
    assert_eq!(stream.cursor, cursor);

    let request = Header::request(stream.binding.incoming, Class::Low, 1, 200).unwrap();
    stream.ledger.request(request).unwrap();
    stream
        .schedule(stream.ledger.has_grant_candidate())
        .unwrap();
    assert!(stream.writing.is_some());
    assert_eq!(stream.ping, Some((ping, true)));
    assert_eq!(fixture.flush_health().await, request.with_kind(Kind::Grant));
}

#[tokio::test(start_paused = true)]
async fn delayed_pong_keeps_one_outstanding_local_probe() {
    let mut fixture = Fixture::new();
    let ping = fixture.local_probe().await;
    for _ in 0..4 {
        tokio::time::advance(IDLE / 2).await;
        fixture.stream.request_ping().unwrap();
        fixture
            .stream
            .schedule(fixture.stream.ledger.has_grant_candidate())
            .unwrap();
        assert_eq!(fixture.stream.ping, Some((ping, true)));
        assert!(fixture.stream.writing.is_none(), "no second probe writer");
        assert_eq!(fixture.stream.next_ping, 1);
    }
    fixture.deliver(ping.with_kind(Kind::Pong)).await.unwrap();
    assert!(!fixture.stream.probe_pending());
    assert_eq!(fixture.stream.next_ping, 2);
    let next = fixture.local_probe().await;
    assert_eq!(next.sequence, 2);
}

#[tokio::test(start_paused = true)]
async fn only_a_grant_pass_that_can_park_registers_for_release() {
    let p = pool(3);
    let mut f = Fixture::with_pool(&p);
    let class = Class::Lane;
    let i = class.index();
    let held: Vec<_> = (0..p.counts[i])
        .map(|_| f.stream.ledger.source.reserve(class, 200).unwrap())
        .collect();
    let header = Header::request(f.stream.binding.incoming, class, 1, 200).unwrap();
    f.stream.ledger.request(header).unwrap();
    f.stream.request_ping().unwrap();
    // Try the blocked grant before the ready ping. The ping guarantees
    // forward progress, so a release subscription would only add work.
    f.stream.cursor = 2;
    let skipped: Option<()> = f
        .stream
        .schedule_with_wait(true, || panic!("writer cannot park"))
        .unwrap();
    assert!(skipped.is_none());
    assert_eq!(f.stream.ledger.reservation_attempts[i], 1);
    assert_eq!(f.flush_health().await.kind().unwrap(), Kind::Ping);

    // The sole remaining rank can park. A release after the pass but
    // before the first poll of the notification must still be observed.
    let (registration, changed) = f
        .stream
        .schedule_with_wait(true, || {
            (BlockedOnRelease::register(&p), p.changed.notified())
        })
        .unwrap()
        .unwrap();
    assert_eq!(p.blocked.load(Ordering::SeqCst), 1);
    assert_eq!(f.stream.ledger.reservation_attempts[i], 2);
    drop(held);
    assert!(futures::FutureExt::now_or_never(changed).is_some());
    drop(registration);
    let funded = f
        .stream
        .schedule_with_wait(true, || BlockedOnRelease::register(&p))
        .unwrap();
    assert!(funded.is_none());
    assert_eq!(p.blocked.load(Ordering::SeqCst), 0);
    assert_eq!(f.stream.ledger.reservation_attempts[i], 3);
    assert_eq!(f.flush_health().await, header.with_kind(Kind::Grant));
}

#[tokio::test(start_paused = true)]
async fn funded_grant_waits_only_for_the_socket_when_the_writer_is_full() {
    use futures::FutureExt as _;

    let p = pool(3);
    let (mut socket, mut remote) = tokio::io::duplex(256);
    socket.write_all(&[0; 256]).await.unwrap();
    let mut stream = Fixture::endpoint::<AdmissionFixture>(&p, socket, 80, 81);
    let request = Header::request(stream.binding.incoming, Class::Lane, 1, 200).unwrap();
    stream.ledger.request(request).unwrap();
    {
        let step = stream.step();
        tokio::pin!(step);
        assert!(step.as_mut().now_or_never().is_none());
        assert_eq!(p.blocked.load(Ordering::SeqCst), 0);
        remote.read_exact(&mut [0; 256]).await.unwrap();
        assert!(step.await.unwrap().is_none());
    }
    assert_eq!(stream.ledger.reservation_attempts[Class::Lane.index()], 1);
    let mut fixture = Fixture { stream, remote };
    assert_eq!(
        fixture.read_control_record().await,
        request.with_kind(Kind::Grant)
    );
}

#[tokio::test(start_paused = true)]
async fn buffered_input_cannot_lose_a_simultaneous_credit_release() {
    use futures::FutureExt as _;

    for read_first in [false, true] {
        let pool = pool(3);
        let mut f = Fixture::with_pool(&pool);
        let lane = Class::Lane.index();
        let held: Vec<_> = (0..pool.counts[lane])
            .map(|_| f.stream.ledger.source.reserve(Class::Lane, 200).unwrap())
            .collect();
        let request = Header::request(f.stream.binding.incoming, Class::Lane, 1, 200).unwrap();
        f.stream.ledger.request(request).unwrap();
        let ping = Header::ping(f.stream.binding.incoming, 1).unwrap();
        let wire = record::seal_record(&f.stream.crypto, &ping, &[]).unwrap();
        f.stream.read_first = read_first;
        {
            let step = f.stream.step();
            tokio::pin!(step);
            assert!(step.as_mut().now_or_never().is_none());
            assert_eq!(pool.blocked.load(Ordering::SeqCst), 1);
            f.remote.write_all(&wire).await.unwrap();
            drop(held);
            assert!(step.await.unwrap().is_none());
        }
        assert_eq!(pool.blocked.load(Ordering::SeqCst), 0);
        assert_eq!(f.stream.authenticated_records(), u64::from(read_first));
        // A winning read retries the reservation on the very next turn.
        // A winning release still gives the buffered ping a read turn.
        if !read_first {
            assert!(f.stream.step().await.unwrap().is_none());
        }
        assert_eq!(f.stream.authenticated_records(), 1);
        assert!(f.stream.step().await.unwrap().is_none());
        assert_eq!(f.stream.ledger.reservation_attempts[lane], 2);
        assert_eq!(f.stream.ledger.granted[lane], 1);
        assert_eq!(
            f.read_control_record().await,
            request.with_kind(Kind::Grant)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn blocked_grants_try_each_class_once_before_a_heartbeat_and_resume_on_release() {
    use futures::FutureExt as _;

    let mut fixture = Fixture::new();
    let mut held = Vec::new();
    for class in Class::ALL {
        let ledger = &mut fixture.stream.ledger;
        for _ in 0..ledger.source.pool.counts[class.index()] {
            held.push(ledger.source.reserve(class, 200).unwrap());
        }
        let request = Header::request(fixture.stream.binding.incoming, class, 1, 200).unwrap();
        ledger.request(request).unwrap();
    }

    fixture.local_probe().await;
    assert_eq!(fixture.stream.ledger.reservation_attempts, [1; CLASS_COUNT]);
    assert!(fixture.stream.ledger.requests.iter().all(|q| q.len() == 1));
    assert_eq!(fixture.stream.ledger.granted, [0; CLASS_COUNT]);

    {
        let step = fixture.stream.step();
        tokio::pin!(step);
        assert!(step.as_mut().now_or_never().is_none());
        drop(held);
        assert!(
            tokio::time::timeout(Duration::from_secs(3), step)
                .await
                .expect("released capacity must wake the waiting stream")
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(fixture.stream.ledger.reservation_attempts, [2; CLASS_COUNT]);
    tokio::time::timeout(Duration::from_secs(3), async {
        for class in Class::ALL {
            loop {
                assert!(fixture.stream.step().await.unwrap().is_none());
                if fixture.stream.writing.is_none() {
                    break;
                }
            }
            let expected = Header::request(fixture.stream.binding.incoming, class, 1, 200)
                .unwrap()
                .with_kind(Kind::Grant);
            assert_eq!(fixture.read_control_record().await, expected);
        }
    })
    .await
    .expect("all six pending grants must reach the peer after release");
    assert!(!fixture.stream.ledger.has_grant_candidate());
}

#[tokio::test(start_paused = true)]
async fn unsolicited_and_duplicate_pongs_fail_without_refreshing_liveness() {
    let mut unsolicited = Fixture::new();
    let header = Header::ping(unsolicited.stream.binding.outgoing, 1)
        .unwrap()
        .with_kind(Kind::Pong);
    assert!(unsolicited.deliver(header).await.is_err());
    assert!(unsolicited.stream.failed);
    assert_eq!(unsolicited.stream.authenticated_records(), 0);
    assert_eq!(unsolicited.stream.next_ping, 1);

    let mut duplicate = Fixture::new();
    let pong = duplicate.local_probe().await.with_kind(Kind::Pong);
    duplicate.deliver(pong).await.unwrap();
    assert!(!duplicate.stream.probe_pending());
    assert!(duplicate.deliver(pong).await.is_err());
    assert!(duplicate.stream.failed);
    assert_eq!(duplicate.stream.authenticated_records(), 1);
    assert_eq!(duplicate.stream.next_ping, 2);
}

#[tokio::test(start_paused = true)]
async fn substituted_pongs_cannot_retire_the_locally_owned_probe() {
    for variant in 0..3 {
        let mut fixture = Fixture::new();
        let ping = fixture.local_probe().await;
        let altered = match variant {
            0 => Header::ping(fixture.stream.binding.outgoing, ping.sequence + 1).unwrap(),
            1 => Header::ping(fixture.stream.binding.incoming, ping.sequence).unwrap(),
            2 => Header::request(
                fixture.stream.binding.outgoing,
                Class::Lane,
                ping.sequence,
                1,
            )
            .unwrap(),
            _ => unreachable!(),
        }
        .with_kind(Kind::Pong);
        assert!(fixture.deliver(altered).await.is_err());
        assert!(fixture.stream.failed);
        assert_eq!(fixture.stream.authenticated_records(), 0);
        assert_eq!(fixture.stream.ping, Some((ping, true)));
        assert_eq!(fixture.stream.next_ping, 1);
    }
}

// Two equal-sized topics share the Low sequence space. The third variant
// distinguishes an otherwise eligible message with a different frame length.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito(decode_from_slice)]
#[norito_schema(name = "iroha_p2p::peer::receive_credit::stream::health_tests::Gossip")]
enum Gossip {
    Public(u8),
    Restricted(u8),
    Larger(u16),
}

thread_local! {
    static GOSSIP_TOPIC_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl ClassifyTopic for Gossip {
    fn topic(&self) -> Topic {
        GOSSIP_TOPIC_CALLS.set(GOSSIP_TOPIC_CALLS.get() + 1);
        match self {
            Self::Public(_) | Self::Larger(_) => Topic::TxGossip,
            Self::Restricted(_) => Topic::TxGossipRestricted,
        }
    }

    fn inbound_topic(bytes: &[u8], flags: u8) -> Result<Option<Topic>, ncore::Error> {
        ncore::validate_header_flags(flags)?;
        match bytes {
            [0 | 2, 0, 0, 0, ..] => Ok(Some(Topic::TxGossip)),
            [1, 0, 0, 0, ..] => Ok(Some(Topic::TxGossipRestricted)),
            _ => Err(ncore::Error::LengthMismatch),
        }
    }
}

struct GossipLink<T: Pload + ClassifyTopic = Gossip> {
    sender: CreditStream<ChaCha20Poly1305, T>,
    receiver: CreditStream<ChaCha20Poly1305, T>,
}

// Each test record fits in the duplex buffer. Stepping one endpoint at a
// time lets the tests pause grants in flight without relying on wall time.
async fn step<T: Pload + ClassifyTopic>(
    stream: &mut CreditStream<ChaCha20Poly1305, T>,
) -> Option<T> {
    tokio::time::timeout(Duration::from_secs(1), stream.step())
        .await
        .expect("expected one duplex record")
        .unwrap()
        .map(|message| message.payload)
}

impl<T: Pload + ClassifyTopic + std::fmt::Debug + PartialEq> GossipLink<T> {
    fn with_maximum(slots: usize, maximum: usize) -> Self {
        let (left, right) = tokio::io::duplex((maximum + ENVELOPE_BYTES).max(4096));
        Self {
            sender: Fixture::endpoint(&pool_with_maximum(slots, maximum), left, 80, 81),
            receiver: Fixture::endpoint(&pool_with_maximum(slots, maximum), right, 81, 80),
        }
    }

    fn enqueue(&mut self, value: T) -> oneshot::Receiver<()> {
        let bytes = self.sender.maximum[Class::Low.index()] + ENVELOPE_BYTES;
        let budget = SharedByteBudget::new(bytes, 0).unwrap();
        let (tx, rx) = oneshot::channel();
        let owner = OutboundPostOwnership::new(budget.try_reserve(bytes, false).unwrap(), Some(tx));
        assert!(self.sender.enqueue(RetainedPost::new(value, owner)).is_ok());
        rx
    }

    async fn request(&mut self, value: T, kind: Kind) -> oneshot::Receiver<()> {
        let ack = self.enqueue(value);
        assert_eq!(step(&mut self.sender).await, None);
        assert_eq!(step(&mut self.receiver).await, None);
        let pending = &self.receiver.ledger.requests[Class::Low.index()];
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].header.kind().unwrap(), kind);
        ack
    }

    async fn grant(&mut self, count: usize) {
        assert_eq!(step(&mut self.receiver).await, None);
        assert_eq!(self.receiver.ledger.granted[Class::Low.index()], count);
        tokio::time::advance(Duration::from_millis(80)).await;
        assert_eq!(step(&mut self.sender).await, None);
    }

    async fn data(&mut self, value: T, mut ack: oneshot::Receiver<()>) {
        assert_eq!(ack.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        assert_eq!(step(&mut self.sender).await, None);
        ack.try_recv()
            .expect("one Data flush must acknowledge the post");
        assert_eq!(step(&mut self.receiver).await, Some(value));
    }
}

impl GossipLink {
    fn new(slots: usize) -> Self {
        Self::with_maximum(slots, 1024)
    }

    async fn trained(slots: usize) -> Self {
        let mut link = Self::new(slots);
        for n in 1..=2 {
            let value = Gossip::Public(n);
            let ack = link.request(value, Kind::Request).await;
            link.grant(1).await;
            link.data(value, ack).await;
        }
        link
    }

    async fn started(grants: usize) -> Self {
        let mut link = Self::trained(grants * 2).await;
        let value = Gossip::Public(3);
        let ack = link.request(value, Kind::RequestRun).await;
        link.grant(grants).await;
        link.data(value, ack).await;
        assert_eq!(link.receiver.ledger.granted[Class::Low.index()], grants - 1);
        link
    }

    async fn spend(&mut self, sequence: u8) {
        let value = Gossip::Public(sequence);
        let ack = self.enqueue(value);
        self.data(value, ack).await;
    }

    // A ready Pong or Grant can be written before or after reading Data.
    // Flush Data first, then drive both legal choices before reading the reply.
    async fn data_crossing_reply(&mut self, value: Gossip, mut ack: oneshot::Receiver<()>) {
        assert_eq!(ack.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        assert_eq!(step(&mut self.sender).await, None);
        ack.try_recv().unwrap();
        let mut delivered = Vec::new();
        for _ in 0..2 {
            delivered.extend(step(&mut self.receiver).await);
        }
        assert_eq!(delivered, [value]);
        tokio::time::advance(Duration::from_millis(80)).await;
        assert_eq!(step(&mut self.sender).await, None);
    }
}

#[tokio::test(start_paused = true)]
async fn enqueue_reads_the_topic_once_for_grant_cap_and_record_preparation() {
    let mut link = GossipLink::new(4);
    GOSSIP_TOPIC_CALLS.set(0);
    let _head = link.enqueue(Gossip::Public(1));
    assert_eq!(GOSSIP_TOPIC_CALLS.get(), 1);
    let _queued = link.enqueue(Gossip::Restricted(2));
    assert_eq!(GOSSIP_TOPIC_CALLS.get(), 2);
}

#[tokio::test(start_paused = true)]
async fn delayed_public_gossip_spends_one_successor_without_an_exchange() {
    let mut link = GossipLink::started(2).await;
    link.spend(4).await;
    assert_eq!(link.sender.authenticated_records(), 3);
    assert_eq!(link.receiver.authenticated_records(), 7);
    let ledger = &link.receiver.ledger;
    assert_eq!(ledger.next[Class::Low.index()], 5);
    assert_eq!(ledger.granted[Class::Low.index()], 0);
    assert_eq!(used(&ledger.source.pool.frames.low), 0);
    assert_eq!(used(&ledger.source.pool.frames.low_decode_scratch), 0);
    assert_eq!(used(&ledger.source.pool.dispatch.low), 0);
}

#[tokio::test(start_paused = true)]
async fn isolated_run_reuses_one_charged_raw_record_until_the_last_flush() {
    let low = Class::Low.index();
    for grants in [2, 4] {
        let mut link = GossipLink::started(grants).await;
        let storage = link.sender.advance_storage.as_ref().unwrap();
        let ptr = storage.record.as_ptr();
        let (next, _) = link.sender.advance.as_ref().unwrap();
        let charge = 2 * usize::try_from(next.plaintext).unwrap() + ENVELOPE_BYTES;
        assert!(storage.lease.matches(&link.sender.send_bytes[low], charge));
        for n in 1..grants {
            let idle = link.sender.advance_storage.as_ref().unwrap();
            assert_eq!(idle.record.as_ptr(), ptr);
            assert!(idle.record.is_empty());
            assert_eq!(idle.spare_raw.capacity(), 0);
            assert_eq!(link.sender.send_bytes[low].retained_total(), charge);
            let value = Gossip::Public(3 + u8::try_from(n).unwrap());
            let ack = link.enqueue(value);
            assert!(link.sender.advance_storage.is_none());
            let Body::Prepared(record, lease) = &link.sender.queued[low][0].body else {
                panic!("an isolated successor must have a prepared record");
            };
            assert_eq!(record.bytes().as_ptr(), ptr);
            assert!(lease.matches(&link.sender.send_bytes[low], charge));
            assert_eq!(link.sender.send_bytes[low].retained_total(), charge);
            link.data(value, ack).await;
        }
        assert!(link.sender.advance_storage.is_none());
        assert_eq!(link.sender.send_bytes[low].retained_total(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn a_grant_run_delivers_four_public_posts_then_needs_a_new_exchange() {
    let mut link = GossipLink::started(4).await;
    let i = Class::Low.index();
    for n in 4..=6 {
        let expected = link.receiver.ledger.requests[i][0].header;
        assert_eq!(expected.sequence, u64::from(n));
        assert_eq!(link.sender.advance, Some((expected, usize::from(7 - n))));
        link.spend(n).await;
        assert_eq!(link.sender.authenticated_records(), 3);
        assert_eq!(link.receiver.ledger.granted[i], usize::from(6 - n));
    }
    assert!(link.sender.advance.is_none());
    assert_eq!(link.receiver.authenticated_records(), 9);
    assert_eq!(link.receiver.ledger.next[i], 7);
    assert_eq!(used(&link.receiver.ledger.source.pool.frames.low), 0);
    let mut ack = link.request(Gossip::Public(7), Kind::RequestRun).await;
    assert_eq!(ack.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    link.grant(4).await;
    link.data(Gossip::Public(7), ack).await;
}

#[tokio::test(start_paused = true)]
async fn unclassified_paths_can_request_runs_but_delayed_backlogs_cannot() {
    let mut local = GossipLink::new(4);
    for n in 1..=3 {
        let value = Gossip::Public(n);
        let kind = if n == 3 {
            Kind::RequestRun
        } else {
            Kind::Request
        };
        let ack = local.request(value, kind).await;
        // Mid-range samples do not select either path.
        assert_eq!(step(&mut local.receiver).await, None);
        tokio::time::advance(Duration::from_millis(10)).await;
        assert_eq!(step(&mut local.sender).await, None);
        local.data(value, ack).await;
    }
    assert_eq!(local.sender.path_delay.path(), record::GossipPath::Unknown);

    // A second post arrives after the first qualifies for a run but before
    // the writer runs. Both requests must leave before waiting for a grant.
    let mut link = GossipLink::trained(4).await;
    let mut third = link.enqueue(Gossip::Public(3));
    let mut fourth = link.enqueue(Gossip::Public(4));
    assert_eq!(step(&mut link.sender).await, None);
    assert_eq!(step(&mut link.sender).await, None);
    // The first grant and the second read may complete in either order.
    for _ in 0..3 {
        assert_eq!(step(&mut link.receiver).await, None);
    }
    let i = Class::Low.index();
    let pending = &link.receiver.ledger.requests[i];
    assert_eq!(pending.len(), 2);
    assert_eq!(pending[0].header.kind().unwrap(), Kind::Request);
    assert_eq!(pending[1].header.kind().unwrap(), Kind::Request);
    assert_eq!(link.receiver.ledger.granted[i], 1);
    assert_eq!(third.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    assert_eq!(fourth.try_recv(), Err(oneshot::error::TryRecvError::Empty));
}

#[tokio::test(start_paused = true)]
async fn one_low_slot_grants_only_current_data_and_requires_a_fresh_request() {
    let mut link = GossipLink::trained(3).await;
    for n in 3..=4 {
        let value = Gossip::Public(n);
        let ack = link.request(value, Kind::RequestRun).await;
        link.grant(1).await;
        link.data(value, ack).await;
    }
    assert_eq!(link.sender.authenticated_records(), 4);
}

#[tokio::test(start_paused = true)]
async fn a_pair_cannot_reserve_above_the_local_gossip_cap() {
    let mut link = GossipLink::trained(4).await;
    // The class maximum remains large enough for another Low topic.
    link.receiver.caps = crate::network::TopicFrameCaps::uniform(1);
    let before = link.receiver.authenticated_records();
    let _ack = link.enqueue(Gossip::Public(3));
    assert_eq!(step(&mut link.sender).await, None);
    assert!(matches!(
        link.receiver.step().await,
        Err(Error::InboundTopicCapExceeded)
    ));
    assert!(link.receiver.failed);
    assert_eq!(link.receiver.authenticated_records(), before);
    assert!(link.receiver.ledger.requests[Class::Low.index()].is_empty());
    assert_eq!(used(&link.receiver.ledger.source.pool.frames.low), 0);
}

#[tokio::test(start_paused = true)]
async fn a_different_topic_or_canonical_length_replaces_the_advance() {
    for (grants, value) in [
        (2, Gossip::Restricted(4)),
        (2, Gossip::Larger(4)),
        (4, Gossip::Restricted(5)),
        (4, Gossip::Larger(5)),
    ] {
        let mut link = GossipLink::started(grants).await;
        if grants == 4 {
            link.spend(4).await;
        }
        let i = Class::Low.index();
        let previous = link.receiver.ledger.requests[i][0].header;
        assert!(link.sender.advance_storage.is_some());
        let ack = link.request(value, Kind::Request).await;
        assert!(link.sender.advance_storage.is_none());
        let current = link.receiver.ledger.requests[i][0].header;
        assert_eq!(current.sequence, previous.sequence);
        assert_eq!(
            current.plaintext == previous.plaintext,
            matches!(value, Gossip::Restricted(_))
        );
        assert!(link.sender.advance.is_none());
        assert_eq!(link.receiver.ledger.granted[i], 0);
        assert_eq!(used(&link.receiver.ledger.source.pool.frames.low), 0);
        link.grant(1).await;
        link.data(value, ack).await;
    }
}

#[tokio::test(start_paused = true)]
async fn run_requests_reject_restricted_data_at_every_position_and_after_downgrade() {
    for (slots, grants, sequence) in [
        (4, 2, 3),
        (4, 2, 4),
        (3, 1, 3),
        (8, 4, 3),
        (8, 4, 4),
        (8, 4, 5),
        (8, 4, 6),
    ] {
        let mut link = GossipLink::trained(slots).await;
        let ack = link.request(Gossip::Public(3), Kind::RequestRun).await;
        link.grant(grants).await;
        if sequence > 3 {
            link.data(Gossip::Public(3), ack).await;
            for n in 4..sequence {
                link.spend(n).await;
            }
        }

        // This raw frame is valid under an ordinary Low reservation. Seal it
        // against the exact granted header to isolate the receiver's topic check.
        let header = link.receiver.ledger.requests[Class::Low.index()][0]
            .header
            .with_kind(Kind::Data);
        assert_eq!(header.sequence, u64::from(sequence));
        assert_eq!(header.zstd_len, 0);
        let value = Gossip::Restricted(4);
        let mut body = Vec::new();
        run::receive_credit_encode(&value, &mut body).unwrap();
        assert_eq!(body.len(), header.body_len().unwrap());
        assert_eq!(
            run::receive_credit_decode::<Gossip>(&body, Class::Low, link.receiver.caps, None)
                .unwrap(),
            value
        );
        let record = record::seal_record(&link.sender.crypto, &header, &body).unwrap();
        let before = link.receiver.authenticated_records();
        link.sender.write.write_all(&record).await.unwrap();
        assert!(matches!(link.receiver.step().await, Err(Error::Format)));
        assert!(link.receiver.failed);
        assert_eq!(link.receiver.authenticated_records(), before);
    }
}

#[tokio::test(start_paused = true)]
async fn unused_advance_returns_before_ping_without_spending_the_sequence() {
    let mut link = GossipLink::started(2).await;
    let i = Class::Low.index();
    assert!(link.sender.advance_storage.is_some());
    link.sender.request_ping().unwrap();
    assert_eq!(step(&mut link.sender).await, None);
    assert!(link.sender.advance_storage.is_none());
    assert_eq!(link.sender.send_bytes[i].retained_total(), 0);
    assert_eq!(step(&mut link.receiver).await, None);
    assert!(link.receiver.pong.is_none());
    assert_eq!(link.receiver.ledger.granted[i], 0);
    assert_eq!(link.receiver.ledger.next[i], 4);
    assert_eq!(used(&link.receiver.ledger.source.pool.frames.low), 0);
    assert_eq!(step(&mut link.sender).await, None);
    assert_eq!(step(&mut link.receiver).await, None);
    assert!(link.receiver.pong.is_some());
    assert_eq!(step(&mut link.receiver).await, None);
    assert_eq!(step(&mut link.sender).await, None);
    assert!(!link.sender.probe_pending());
    let value = Gossip::Public(4);
    let ack = link.request(value, Kind::Request).await;
    link.grant(1).await;
    link.data(value, ack).await;
    // Both ordinary requests must follow the heartbeat, even though the
    // previous delay samples still identify a slow path.
    let fifth = link.request(Gossip::Public(5), Kind::Request).await;
    link.grant(1).await;
    link.data(Gossip::Public(5), fifth).await;
    let sixth = link.request(Gossip::Public(6), Kind::RequestRun).await;
    link.grant(2).await;
    link.data(Gossip::Public(6), sixth).await;
}

#[tokio::test(start_paused = true)]
async fn heartbeat_returns_only_the_unused_run_suffix_ahead_of_committed_data() {
    let mut link = GossipLink::started(4).await;
    let i = Class::Low.index();
    let mut fourth = link.enqueue(Gossip::Public(4));
    // The heartbeat rank comes before Data on this turn. Return covers
    // sequences 5 and 6. The unflushed fourth post still owns its grant.
    link.sender.request_ping().unwrap();
    assert_eq!(step(&mut link.sender).await, None);
    assert_eq!(step(&mut link.receiver).await, None);
    assert!(link.sender.advance.is_none());
    assert_eq!(link.receiver.ledger.next[i], 4);
    assert_eq!(link.receiver.ledger.granted[i], 1);
    assert_eq!(link.receiver.ledger.requests[i].len(), 1);
    assert_eq!(fourth.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    assert_eq!(step(&mut link.sender).await, None);
    assert_eq!(step(&mut link.receiver).await, None);
    assert!(link.receiver.pong.is_some());
    link.data_crossing_reply(Gossip::Public(4), fourth).await;
    assert!(!link.sender.probe_pending());
    assert_eq!(used(&link.receiver.ledger.source.pool.frames.low), 0);
    let fifth = link.request(Gossip::Public(5), Kind::Request).await;
    assert_eq!(link.receiver.ledger.requests[i][0].header.sequence, 5);
    link.grant(1).await;
    link.data(Gossip::Public(5), fifth).await;
}

#[tokio::test(start_paused = true)]
async fn backlog_after_a_run_grant_replaces_the_suffix_but_keeps_its_committed_prefix() {
    let mut link = GossipLink::started(4).await;
    let i = Class::Low.index();
    let fourth = link.enqueue(Gossip::Public(4));
    let fifth = link.enqueue(Gossip::Public(5));
    // The ordinary request for 5 crosses before Data 4. It declines 5
    // and 6 together, but the sender can still spend 4 in FIFO order.
    assert!(link.sender.advance.is_none());
    assert_eq!(step(&mut link.sender).await, None);
    assert_eq!(step(&mut link.receiver).await, None);
    let pending = &link.receiver.ledger.requests[i];
    assert_eq!(pending.len(), 2);
    assert_eq!(link.receiver.ledger.granted[i], 1);
    assert_eq!(pending[0].header.sequence, 4);
    assert_eq!(pending[1].header.sequence, 5);
    assert_eq!(pending[1].header.kind().unwrap(), Kind::Request);
    link.data_crossing_reply(Gossip::Public(4), fourth).await;
    assert_eq!(link.receiver.ledger.granted[i], 1);
    link.data(Gossip::Public(5), fifth).await;
    assert_eq!(link.receiver.ledger.next[i], 6);
    assert_eq!(link.receiver.ledger.granted[i], 0);
    assert_eq!(used(&link.receiver.ledger.source.pool.frames.low), 0);
    let sixth = link.request(Gossip::Public(6), Kind::Request).await;
    link.grant(1).await;
    link.data(Gossip::Public(6), sixth).await;
}

#[tokio::test(start_paused = true)]
async fn pipelined_request_crossing_a_pair_or_run_requires_its_own_grant() {
    for grants in [2, 4] {
        let mut link = GossipLink::trained(grants * 2).await;
        let third = link.request(Gossip::Public(3), Kind::RequestRun).await;
        let i = Class::Low.index();
        // The grant is sealed but has not reached the sender. Queue the next
        // request now. Either order of the receiver's read and write is valid.
        link.receiver.schedule(true).unwrap();
        assert_eq!(link.receiver.ledger.granted[i], grants);
        let mut fourth = link.enqueue(Gossip::Public(4));
        assert_eq!(step(&mut link.sender).await, None);
        for _ in 0..2 {
            assert_eq!(step(&mut link.receiver).await, None);
        }
        assert_eq!(link.receiver.ledger.granted[i], 1);
        let pending = &link.receiver.ledger.requests[i];
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[1].header.kind().unwrap(), Kind::Request);
        assert_eq!(step(&mut link.sender).await, None);
        assert!(link.sender.advance.is_none());
        assert!(link.sender.queued[i][1].phase == Phase::Requested);
        link.data_crossing_reply(Gossip::Public(3), third).await;
        assert_eq!(fourth.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        link.data(Gossip::Public(4), fourth).await;
    }
}

#[tokio::test(start_paused = true)]
async fn unsolicited_or_substituted_pair_or_run_grants_fence_the_sender() {
    for (kind, response, sequence_mismatch) in [
        (Kind::Request, Kind::GrantPair, false),
        (Kind::Request, Kind::GrantRun, false),
        (Kind::RequestRun, Kind::GrantPair, false),
        (Kind::RequestRun, Kind::GrantRun, false),
        (Kind::RequestRun, Kind::GrantRun, true),
    ] {
        let mut link = if kind == Kind::RequestRun {
            GossipLink::trained(4).await
        } else {
            GossipLink::new(4)
        };
        let mut ack = link.request(Gossip::Public(3), kind).await;
        let mut grant = link.receiver.ledger.requests[Class::Low.index()][0]
            .header
            .with_kind(response);
        if sequence_mismatch {
            grant.sequence += 1;
        } else if kind == Kind::RequestRun {
            grant.plaintext += 1;
        }
        let before = link.sender.authenticated_records();
        link.receiver.writing = Some(
            Writing::controls(
                &link.receiver.crypto,
                &link.receiver.reading.layout,
                &[grant],
                Vec::new(),
            )
            .unwrap(),
        );
        assert_eq!(step(&mut link.receiver).await, None);
        assert!(link.sender.step().await.is_err());
        assert!(link.sender.failed);
        assert!(link.sender.advance.is_none());
        assert_eq!(link.sender.authenticated_records(), before);
        assert_eq!(ack.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    }
}

#[tokio::test(start_paused = true)]
async fn a_replayed_run_grant_cannot_refill_a_partly_spent_run() {
    let mut link = GossipLink::started(4).await;
    link.spend(4).await;
    let remaining = link.sender.advance;
    let mut replay = remaining.unwrap().0.with_kind(Kind::GrantRun);
    replay.sequence = 3;
    let before = link.sender.authenticated_records();
    link.receiver.writing = Some(
        Writing::controls(
            &link.receiver.crypto,
            &link.receiver.reading.layout,
            &[replay],
            Vec::new(),
        )
        .unwrap(),
    );
    assert_eq!(step(&mut link.receiver).await, None);
    assert!(matches!(link.sender.step().await, Err(Error::Format)));
    assert!(link.sender.failed);
    assert_eq!(link.sender.advance, remaining);
    assert_eq!(link.sender.authenticated_records(), before);
}

// Repeated bytes make the delayed path compress the body. Tail still names
// the full canonical length, and carries no compressed extent of its own.
#[derive(Clone, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito(decode_from_slice)]
#[norito_schema(name = "iroha_p2p::peer::receive_credit::stream::health_tests::LargeGossip")]
struct LargeGossip(Vec<u8>);

impl ClassifyTopic for LargeGossip {
    fn topic(&self) -> Topic {
        Topic::TxGossip
    }

    fn inbound_topic(_: &[u8], flags: u8) -> Result<Option<Topic>, ncore::Error> {
        ncore::validate_header_flags(flags)?;
        Ok(Some(Topic::TxGossip))
    }
}

fn large(n: u8) -> LargeGossip {
    LargeGossip(vec![n; 4096])
}

#[tokio::test(start_paused = true)]
async fn a_flushed_control_cell_is_reused_without_replaying_the_previous_record() {
    let mut fixture = Fixture::new();
    let ping = fixture.local_probe().await;
    let buffer = &fixture.stream.control_buffer;
    assert!(buffer.is_empty());
    assert!((1..=ENVELOPE_BYTES).contains(&buffer.capacity()));
    let ptr = buffer.as_ptr();
    fixture.deliver(ping.with_kind(Kind::Pong)).await.unwrap();
    fixture.stream.request_ping().unwrap();
    fixture.stream.schedule(false).unwrap();
    let writer = fixture.stream.writing.as_ref().unwrap();
    assert_eq!(writer.offset, 0);
    assert_eq!(writer.record.as_ptr(), ptr);
    assert_eq!(fixture.stream.control_buffer.capacity(), 0);
    let next = fixture.flush_health().await;
    assert_eq!(next.kind().unwrap(), Kind::Ping);
    assert_eq!(next.sequence, ping.sequence + 1);
    assert_eq!(fixture.stream.control_buffer.as_ptr(), ptr);
    assert!(fixture.stream.control_buffer.is_empty());
}

#[tokio::test(start_paused = true)]
async fn grouped_controls_resume_across_partial_writes_and_authenticate_separately() {
    let cipher = crypto();
    let headers = [1, 2].map(|n| Header::request([5; 32], Class::Low, n, 65536).unwrap());
    let layout = Header::layout().unwrap();
    let mut write = Writing::controls(&cipher, &layout, &headers, Vec::new()).unwrap();
    let (mut tx, mut rx) = tokio::io::duplex(7);
    let mut wire = Vec::new();
    loop {
        let done = write.advance(&mut tx).await.unwrap();
        let start = wire.len();
        wire.resize(write.offset, 0);
        rx.read_exact(&mut wire[start..]).await.unwrap();
        assert_eq!(done, write.offset == write.record.len());
        if done {
            break;
        }
    }
    assert_eq!(wire, write.record);
    let width = wire.len() / headers.len();
    let start = 4 + Header::layout().unwrap().frame_len();
    assert_ne!(&wire[start..width], &wire[width + start..]);
    for (i, slot) in wire.chunks_exact_mut(width).enumerate() {
        let (prefix, body) = slot.split_at_mut(start);
        assert_eq!(&prefix[4..], headers[i].bytes().unwrap());
        let other = headers[1 - i].bytes().unwrap();
        assert!(record::open(&cipher, &other, &mut body.to_vec()).is_err());
        assert!(
            record::open(&cipher, &prefix[4..], body)
                .unwrap()
                .is_empty()
        );
    }
    assert!(Writing::controls(&cipher, &layout, &[], Vec::new()).is_err());
    let oversized = vec![headers[0]; ENVELOPE_BYTES / width + 1];
    assert!(Writing::controls(&cipher, &layout, &oversized, Vec::new()).is_err());
    assert!(
        Writing::controls(
            &cipher,
            &layout,
            &[headers[0].with_kind(Kind::Data)],
            Vec::new()
        )
        .is_err()
    );
}

#[tokio::test(start_paused = true)]
async fn large_isolated_runs_bound_idle_storage_by_allocation_and_never_send_tails() {
    use rand::{Rng, SeedableRng, rngs::StdRng};

    let low = Class::Low.index();
    // A 512 KiB payload exceeds the negotiated bound once framed. Smaller
    // requests can still be downgraded by the available per-source window.
    for (kib, count, kind) in [
        (64, 4, Kind::RequestRun),
        // A 96 KiB repeated body compresses to very few bytes but the
        // reserved output capacity still exceeds the idle parking bound.
        (96, 4, Kind::RequestRun),
        (256, 2, Kind::RequestRun),
        (384, 1, Kind::RequestRun),
        (512, 1, Kind::Request),
    ] {
        let mut value = LargeGossip(vec![3; kib * 1024]);
        let length = norito::encode_canonical(&value).unwrap().len();
        let mut link = GossipLink::with_bulk_limit(length);
        for _ in 0..2 {
            let ack = link.request(value.clone(), Kind::Request).await;
            link.grant(1).await;
            link.data(value.clone(), ack).await;
        }
        for n in 0..count {
            // Include raw Data while a successor grant remains outstanding.
            if n == 0 {
                StdRng::from_seed([57; 32]).fill_bytes(&mut value.0);
            } else {
                value.0.fill(n as u8);
            }
            let ack = if n == 0 {
                let ack = link.request(value.clone(), kind).await;
                link.grant(count).await;
                ack
            } else {
                link.enqueue(value.clone())
            };
            link.data(value.clone(), ack).await;
            let remaining = count - n - 1;
            let ledger = &link.receiver.ledger;
            assert_eq!(ledger.granted[low], remaining);
            assert_eq!(
                ledger.unspent_bytes[low],
                remaining * (length + ENVELOPE_BYTES)
            );
            if kib == 64 && n != 0 && remaining != 0 {
                let storage = link.sender.advance_storage.as_ref().unwrap();
                assert!(storage.record.is_empty());
                assert!((1..=MEDIUM_LOW_MIN).contains(&storage.record.capacity()));
                assert_eq!(storage.spare_raw.capacity(), 0);
                assert_eq!(
                    link.sender.send_bytes[low].retained_total(),
                    2 * length + ENVELOPE_BYTES
                );
            } else {
                assert_eq!(link.sender.send_bytes[low].retained_total(), 0);
                assert!(link.sender.advance_storage.is_none());
            }
            assert!(link.sender.pending_tail.is_none());
            assert!(link.receiver.expected_tail.is_none());
        }
        assert!(link.sender.advance.is_none());
        link.assert_quiet().await;
    }
}

async fn compressed_advance() -> (GossipLink<LargeGossip>, LargeGossip, usize) {
    let value = LargeGossip(vec![1; MEDIUM_LOW_MIN]);
    let length = norito::encode_canonical(&value).unwrap().len();
    let mut link = GossipLink::with_bulk_limit(length);
    for _ in 0..2 {
        let ack = link.request(value.clone(), Kind::Request).await;
        link.grant(1).await;
        link.data(value.clone(), ack).await;
        assert!(link.sender.advance_storage.is_none());
    }
    let ack = link.request(value.clone(), Kind::RequestRun).await;
    link.grant(4).await;
    link.data(value.clone(), ack).await;
    (link, value, length)
}

#[tokio::test(start_paused = true)]
async fn a_funded_advance_reuses_only_the_bounded_compressed_wire_buffer() {
    let low = Class::Low.index();
    let (mut link, mut value, length) = compressed_advance().await;
    let ptr = link
        .sender
        .advance_storage
        .as_ref()
        .unwrap()
        .record
        .as_ptr();
    for n in 2..=4 {
        value.0.fill(n);
        let ack = link.enqueue(value.clone());
        assert!(link.sender.advance_storage.is_none());
        let Body::Prepared(record, lease) = &link.sender.queued[low][0].body else {
            panic!("a funded successor should be prepared");
        };
        assert_eq!(record.bytes().as_ptr(), ptr);
        assert!(lease.matches(&link.sender.send_bytes[low], 2 * length + ENVELOPE_BYTES));
        link.data(value.clone(), ack).await;
    }
    assert!(link.sender.advance_storage.is_none());
    assert_eq!(link.sender.send_bytes[low].retained_total(), 0);
}

#[tokio::test(start_paused = true)]
async fn mismatched_post_releases_the_compressed_advance_charge() {
    let low = Class::Low.index();
    let (mut link, mut value, _) = compressed_advance().await;
    assert!(link.sender.advance_storage.is_some());

    value.0.truncate(MEDIUM_LOW_MIN / 2);
    let shorter = norito::encode_canonical(&value).unwrap().len();
    let ack = link.request(value.clone(), Kind::Request).await;
    assert!(link.sender.advance_storage.is_none());
    assert_eq!(
        link.sender.send_bytes[low].retained_total(),
        2 * shorter + ENVELOPE_BYTES
    );
    link.grant(1).await;
    link.data(value, ack).await;
    assert_eq!(link.sender.send_bytes[low].retained_total(), 0);
}

#[tokio::test(start_paused = true)]
async fn bulk_compression_keeps_both_buffers_for_a_successor_arriving_during_the_write() {
    let low = Class::Low.index();
    for kib in [64, 256] {
        let first = LargeGossip(vec![1; kib * 1024]);
        let length = norito::encode_canonical(&first).unwrap().len();
        let charge = 2 * length + ENVELOPE_BYTES;
        let mut link = GossipLink::with_bulk_limit(length);
        let ack = link.request(first.clone(), Kind::Request).await;
        link.grant(1).await;
        link.sender.schedule(false).unwrap();
        assert!(link.sender.queued[low].is_empty());
        let writer = link.sender.writing.as_ref().unwrap();
        assert!(writer.record.len() < length);
        assert!(writer.spare_raw.is_empty());
        assert!(writer.spare_raw.capacity() > length);
        assert!(writer.record.capacity() + writer.spare_raw.capacity() <= charge);
        let raw = writer.spare_raw.as_ptr();
        let packed = writer.record.as_ptr();

        let second = LargeGossip(vec![2; first.0.len()]);
        let next_ack = link.enqueue(second.clone());
        assert_eq!(link.sender.send_bytes[low].retained_total(), charge);
        link.data(first, ack).await;
        let Body::Prepared(record, _) = &link.sender.queued[low][0].body else {
            panic!("the successor must be prepared only after flush");
        };
        assert_eq!(record.spare_raw.as_ptr(), raw);
        assert_eq!(record.bytes().as_ptr(), packed);
        assert_eq!(link.sender.send_bytes[low].retained_total(), charge);
        assert_eq!(step(&mut link.sender).await, None);
        assert_eq!(step(&mut link.receiver).await, None);
        link.grant(1).await;
        link.data(second, next_ack).await;
        assert!(link.sender.writing.is_none());
        assert!(link.sender.advance_storage.is_none());
        assert_eq!(link.sender.send_bytes[low].retained_total(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn immediate_and_promoted_medium_posts_use_identical_fast_compression() {
    let low = Class::Low.index();
    let payload = LargeGossip(
        (0..65536u32)
            .map(|i| ((i % 647) * 19 + i / 4096) as u8)
            .collect(),
    );
    let canonical = norito::encode_canonical(&payload).unwrap();
    let mut link = GossipLink::with_bulk_limit(canonical.len());
    let inspect = |link: &GossipLink<LargeGossip>, level| {
        assert_eq!(link.sender.path_delay.path(), record::GossipPath::Unknown);
        let Body::Prepared(prepared, _) = &link.sender.queued[low][0].body else {
            panic!("expected the prepared head");
        };
        let mut reference = zstd::bulk::Compressor::new(level).unwrap();
        reference
            .set_parameter(zstd::zstd_safe::CParameter::HashLog(10))
            .unwrap();
        reference
            .set_parameter(zstd::zstd_safe::CParameter::MinMatch(6))
            .unwrap();
        let expected = reference.compress(&canonical).unwrap();
        let bytes = prepared.bytes();
        let end = 4 + link.sender.reading.layout.frame_len();
        let header = Header::decode(&bytes[4..end]).unwrap();
        assert_eq!(header.zstd_len as usize, expected.len());
        let start = end + core::mem::size_of::<aead::Nonce<ChaCha20Poly1305>>();
        assert_eq!(&bytes[start..start + expected.len()], &expected);
        expected
    };
    let ack = link.request(payload.clone(), Kind::Request).await;
    let first = inspect(&link, -7);
    link.grant(1).await;
    link.sender.schedule(false).unwrap();
    let second_ack = link.enqueue(payload.clone());
    link.data(payload.clone(), ack).await;
    let second = inspect(&link, -7);
    assert_eq!(first, second);
    assert_eq!(step(&mut link.sender).await, None);
    assert_eq!(step(&mut link.receiver).await, None);
    link.grant(1).await;
    link.data(payload, second_ack).await;
}

#[tokio::test(start_paused = true)]
async fn compressed_successors_reuse_storage_only_with_the_matching_charge() {
    let mut link = GossipLink::with_maximum(16, 20 * 1024);
    let low = Class::Low.index();
    let first = LargeGossip(vec![1; 17 * 1024]);
    let ack = link.request(first.clone(), Kind::Request).await;
    link.grant(1).await;
    let second = LargeGossip(vec![2; 17 * 1024]);
    let next_ack = link.enqueue(second.clone());
    let Body::Prepared(record, _) = &link.sender.queued[low][0].body else {
        panic!("first record should be prepared");
    };
    assert!(record.bytes().len() < first.0.len());
    assert_eq!(
        record.spare_raw.capacity(),
        0,
        "no small queued successor at preparation"
    );
    let ptr = record.bytes().as_ptr();
    link.sender.cursor = REQUEST_RANKS[low].trailing_zeros() as usize + 1;
    link.data(first, ack).await;
    let Body::Prepared(record, _) = &link.sender.queued[low][0].body else {
        panic!("second record should be prepared");
    };
    assert_eq!(record.bytes().as_ptr(), ptr);
    assert_eq!(step(&mut link.sender).await, None);
    assert_eq!(step(&mut link.receiver).await, None);
    link.grant(1).await;
    let third = LargeGossip(vec![3; 19 * 1024]);
    let length = norito::encode_canonical(&third).unwrap().len();
    let last_ack = link.enqueue(third.clone());
    link.sender.cursor = REQUEST_RANKS[low].trailing_zeros() as usize + 1;
    link.data(second, next_ack).await;
    assert_eq!(
        link.sender.send_bytes[low].retained_total(),
        2 * length + ENVELOPE_BYTES
    );
    assert_eq!(step(&mut link.sender).await, None);
    assert_eq!(step(&mut link.receiver).await, None);
    link.grant(1).await;
    link.data(third, last_ack).await;
    assert_eq!(link.sender.send_bytes[low].retained_total(), 0);
}

#[tokio::test(start_paused = true)]
async fn large_wire_storage_follows_only_the_next_matching_grant() {
    let pool = super::super::tests::pool_with_sources(16, 20 * 1024, 1);
    let (mut remote, socket) = tokio::io::duplex(24 * 1024);
    let mut receiver = Fixture::endpoint::<LargeGossip>(&pool, socket, 81, 80);
    let low = Class::Low.index();
    let mut records = Vec::new();
    for (n, size) in [17, 17, 18].into_iter().enumerate() {
        let value = LargeGossip(vec![n as u8; size * 1024]);
        let canonical = norito::encode_canonical(&value).unwrap();
        let request = Header::request(
            receiver.binding.incoming,
            Class::Low,
            n as u64 + 1,
            canonical.len(),
        )
        .unwrap();
        receiver.ledger.request(request).unwrap();
        let data = receiver
            .ledger
            .next_grant()
            .unwrap()
            .unwrap()
            .with_kind(Kind::Data);
        let wire = record::seal_record(&receiver.crypto, &data, &canonical).unwrap();
        records.push((value, wire));
    }
    let mut first = None;
    for (i, (value, wire)) in records.into_iter().enumerate() {
        remote.write_all(&wire).await.unwrap();
        assert!(
            receiver
                .reading
                .advance::<ChaCha20Poly1305>(
                    &mut *receiver.read,
                    &mut receiver.ledger,
                    &receiver.binding,
                    false,
                )
                .await
                .unwrap()
        );
        let ptr = receiver.reading.body.as_ptr();
        if i < 2 {
            assert_eq!(*first.get_or_insert(ptr), ptr);
        }
        assert_eq!(receiver.receive().unwrap().unwrap().payload, value);
        assert_eq!(receiver.reading.body.capacity(), 0);
        if let Some(next) = receiver.ledger.requests[low].front() {
            let storage = &next.reservation.as_ref().unwrap().wire_buffer;
            assert!(storage.is_empty());
            if i == 0 {
                assert_eq!(storage.as_ptr(), ptr);
            } else {
                assert_eq!(storage.capacity(), 0, "size change must drop the buffer");
            }
        }
    }
    assert_eq!(used(&pool.frames.low), 0);
    assert_eq!(used(&pool.frames.low_decode_scratch), 0);
}

#[tokio::test(start_paused = true)]
async fn compressed_queue_reuses_both_buffers_until_raw_fallback_or_resize() {
    use rand::{Rng, SeedableRng, rngs::StdRng};

    let mut link = GossipLink::warm(16).await;
    let low = Class::Low.index();
    let mut opaque = large(6);
    StdRng::from_seed([57; 32]).fill_bytes(&mut opaque.0);
    let posts = [
        large(3),
        large(4),
        large(5),
        opaque,
        large(7),
        LargeGossip(vec![8; 5120]),
    ]
    .map(|payload| (link.enqueue(payload.clone()), payload));

    // Queue the complete window before spending any grant. The first head
    // was prepared immediately, before a successor was known to exist.
    for _ in &posts {
        assert_eq!(step(&mut link.sender).await, None);
    }
    while link.receiver.ledger.granted[low] < posts.len() {
        assert_eq!(step(&mut link.receiver).await, None);
    }
    tokio::time::advance(Duration::from_millis(80)).await;

    let mut raw = None;
    let mut packed = None;
    for (i, (ack, payload)) in posts.into_iter().enumerate() {
        let length = norito::encode_canonical(&payload).unwrap().len();
        assert_eq!(step(&mut link.sender).await, None);
        link.sender.schedule(false).unwrap();
        let write = link.sender.writing.as_ref().unwrap();
        let charge = 2 * length + ENVELOPE_BYTES;
        assert_eq!(link.sender.send_bytes[low].retained_total(), charge);
        assert!(write.record.capacity() + write.spare_raw.capacity() <= charge);
        assert!(write.spare_raw.is_empty());
        if i < 3 {
            assert!(write.record.len() < length);
            let ptr = write.record.as_ptr();
            assert_eq!(*packed.get_or_insert(ptr), ptr);
        }
        if matches!(i, 1 | 2) {
            assert!(write.spare_raw.capacity() > length);
            let ptr = write.spare_raw.as_ptr();
            assert_eq!(*raw.get_or_insert(ptr), ptr);
        } else {
            assert_eq!(write.spare_raw.capacity(), 0);
        }
        if i == 3 {
            // The incompressible post uses the cleared canonical allocation
            // as its actual wire record and drops the packed allocation.
            assert!(write.record.len() > length);
            assert_eq!(Some(write.record.as_ptr()), raw);
        }
        link.data(payload, ack).await;
    }
    assert!(link.sender.writing.is_none());
    assert_eq!(link.sender.send_bytes[low].retained_total(), 0);
}

#[tokio::test(start_paused = true)]
async fn compressed_window_transfers_scratch_only_between_matching_funded_grants() {
    let mut link = GossipLink::<LargeGossip>::with_maximum(16, 8192);
    let low = Class::Low.index();
    let mut records = Vec::new();
    let mut charge = 0;
    for (n, size) in [4096, 4096, 4096, 5120].into_iter().enumerate() {
        let payload = LargeGossip(vec![n as u8; size]);
        let frame = norito::encode_canonical(&payload).unwrap();
        let request = Header::request(
            link.receiver.binding.incoming,
            Class::Low,
            n as u64 + 1,
            frame.len(),
        )
        .unwrap();
        link.receiver.ledger.request(request).unwrap();
        assert_eq!(
            link.receiver.ledger.next_grant().unwrap(),
            Some(request.with_kind(Kind::Grant))
        );
        charge += frame.len() + ENVELOPE_BYTES;
        let mut data = request.with_kind(Kind::Data);
        let packed = zstd::bulk::compress(&frame, 1).unwrap();
        data.zstd_len = u32::try_from(packed.len()).unwrap();
        let wire = record::seal_record(&link.sender.crypto, &data, &packed).unwrap();
        records.push((payload, frame.len(), wire));
    }
    let mut allocation = None;
    for (i, (expected, len, wire)) in records.into_iter().enumerate() {
        link.sender.write.write_all(&wire).await.unwrap();
        assert_eq!(step(&mut link.receiver).await, Some(expected));
        charge -= len + ENVELOPE_BYTES;
        let ledger = &link.receiver.ledger;
        assert_eq!(used(&ledger.source.pool.frames.low_decode_scratch), charge);
        if let Some(head) = ledger.requests[low].front() {
            let storage = &head.reservation.as_ref().unwrap().decode_buffer;
            assert!(storage.is_empty());
            if i < 2 {
                assert!((len..=len + ENVELOPE_BYTES).contains(&storage.capacity()));
                let ptr = storage.as_ptr();
                assert_eq!(*allocation.get_or_insert(ptr), ptr);
            } else {
                assert_eq!(storage.capacity(), 0);
            }
        }
    }
    assert_eq!(charge, 0);
    assert!(link.receiver.ledger.requests[low].is_empty());
}

#[tokio::test(start_paused = true)]
async fn large_low_requests_share_one_bounded_write_but_keep_independent_grants() {
    let mut link = GossipLink::with_maximum(16, 20 * 1024);
    let mut acks: Vec<_> = (0..5)
        .map(|n| link.enqueue(LargeGossip(vec![n; 17 * 1024])))
        .collect();
    let low = Class::Low.index();
    link.sender.schedule(false).unwrap();
    let write = link.sender.writing.as_ref().unwrap();
    let width = 4
        + Header::layout().unwrap().frame_len()
        + record::encrypted_len::<ChaCha20Poly1305>(0).unwrap();
    let count = (ENVELOPE_BYTES / width).min(4);
    assert!(count >= 2);
    assert_eq!(write.record.len(), count * width);
    assert!(write.record.capacity() <= ENVELOPE_BYTES);
    let allocation = write.record.as_ptr();
    assert!(write.ownership.is_none());
    assert!(link.sender.queued[low][count].phase == Phase::Waiting);
    assert_eq!(step(&mut link.sender).await, None);
    assert!(link.sender.writing.is_none());
    assert_eq!(link.sender.control_buffer.as_ptr(), allocation);
    assert!(link.sender.control_buffer.is_empty());
    // A shorter control reuses the group allocation, not its prior extent.
    link.sender.request_ping().unwrap();
    link.sender.cursor = PING_RANK;
    link.sender.schedule(false).unwrap();
    let ping = link.sender.writing.as_ref().unwrap();
    assert_eq!(ping.record.as_ptr(), allocation);
    assert_eq!(ping.record.len(), width);

    // Each control is separately framed and authenticated by the ordinary
    // reader. No Data is eligible before its own grant arrives.
    while link.receiver.authenticated_records() < count as u64 {
        assert_eq!(step(&mut link.receiver).await, None);
    }
    let pending = &link.receiver.ledger.requests[low];
    assert_eq!(pending.len(), count);
    for (i, request) in pending.iter().enumerate() {
        assert_eq!(request.header.sequence, i as u64 + 1);
        assert_eq!(request.header.kind().unwrap(), Kind::Request);
        assert!(link.sender.queued[low][i].phase == Phase::Requested);
    }
    for ack in &mut acks {
        assert_eq!(ack.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    }
}

#[tokio::test(start_paused = true)]
async fn only_bulk_requests_group_before_a_granted_bulk_head() {
    let low = Class::Low.index();
    // A mixed FIFO must check the granted head, the winning Request
    // and every queued successor independently.
    for (head, request, suffix, grouped) in [
        (64, 64, 64, false),
        (64, 256, 256, false),
        (256, 64, 256, false),
        (256, 256, 64, false),
        (256, 256, 256, true),
    ] {
        let mut link = GossipLink::with_bulk_limit(257 * 1024);
        let value = LargeGossip(vec![1; head * 1024]);
        let mut first = link.request(value.clone(), Kind::Request).await;
        link.grant(1).await;
        let mut second = link.enqueue(LargeGossip(vec![2; request * 1024]));
        let mut third = link.enqueue(LargeGossip(vec![3; suffix * 1024]));

        link.sender.cursor = REQUEST_RANKS[low].trailing_zeros() as usize;
        assert_eq!(step(&mut link.sender).await, None);
        let queue = &link.sender.queued[low];
        assert!(queue[0].phase == Phase::Granted);
        assert!(queue[1].phase == Phase::Requested);
        let expected = if grouped {
            Phase::Requested
        } else {
            Phase::Waiting
        };
        assert!(queue[2].phase == expected, "KiB {head}/{request}/{suffix}");
        assert_eq!(first.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        assert_eq!(step(&mut link.sender).await, None);
        first
            .try_recv()
            .expect("next turn flushes the granted head");
        for ack in [&mut second, &mut third] {
            assert_eq!(ack.try_recv(), Err(oneshot::error::TryRecvError::Empty));
        }
        // Check the actual authenticated prefix before the first Data.
        loop {
            if let Some(message) = step(&mut link.receiver).await {
                assert_eq!(message, value);
                break;
            }
        }
        assert_eq!(
            link.receiver.ledger.requests[low].len(),
            1 + usize::from(grouped)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn buffered_low_requests_share_grant_writes_only_after_the_first_reply() {
    let mut link = GossipLink::with_bulk_limit(384 * 1024);
    let low = Class::Low.index();
    let slots = control_slots::<ChaCha20Poly1305>(&link.receiver.reading.layout).unwrap();
    assert_eq!(slots, CONTROL_GROUP);
    let mut posts: Vec<_> = (0..=slots)
        .map(|i| {
            let value = LargeGossip(vec![i as u8; MEDIUM_LOW_MIN]);
            (link.enqueue(value.clone()), value)
        })
        .collect();
    // Two request writes. The first grant never waits for a partner.
    for _ in 0..2 {
        assert_eq!(step(&mut link.sender).await, None);
    }
    assert_eq!(step(&mut link.receiver).await, None);
    assert_eq!(link.receiver.authenticated_records(), 1);
    assert_eq!(step(&mut link.receiver).await, None);
    assert_eq!(link.receiver.ledger.granted[low], 1);
    assert_eq!(step(&mut link.receiver).await, None);
    assert_eq!(link.receiver.authenticated_records(), posts.len() as u64);
    link.receiver.schedule(true).unwrap();
    let write = link.receiver.writing.as_ref().unwrap();
    let width = 4
        + link.receiver.reading.layout.frame_len()
        + record::encrypted_len::<ChaCha20Poly1305>(0).unwrap();
    assert_eq!(write.record.len(), slots * width);
    assert!(write.record.capacity() <= ENVELOPE_BYTES);
    assert!(write.ownership.is_none());
    assert_eq!(link.receiver.ledger.granted[low], posts.len());
    assert_eq!(step(&mut link.receiver).await, None);
    for (ack, _) in &mut posts {
        assert_eq!(ack.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    }
    // The regular sender authenticates each grant separately. Only its
    // matching Data flush may acknowledge the post.
    for (ack, value) in posts {
        assert_eq!(step(&mut link.sender).await, None);
        link.data(value, ack).await;
    }
    assert_eq!(link.receiver.ledger.granted[low], 0);
    assert_eq!(link.receiver.ledger.unspent_bytes[low], 0);
}

#[tokio::test(start_paused = true)]
async fn equal_low_grants_share_one_reservation_but_keep_exact_class_owners() {
    let low = Class::Low.index();
    let size = 256 * 1024;
    let charge = size + ENVELOPE_BYTES;
    let mut link = GossipLink::with_bulk_limit(4 * charge);
    let stream = &mut link.receiver;
    let ledger = &mut stream.ledger;
    let pool = Arc::clone(&ledger.source.pool);
    for sequence in 1..=4 {
        ledger
            .request(Header::request(stream.binding.incoming, Class::Low, sequence, size).unwrap())
            .unwrap();
    }
    let first = ledger.next_grant().unwrap().unwrap();
    let cursor = ledger.cursor;
    let mut slots = [first; 3];
    assert_eq!(ledger.extend_low_grants(&mut slots).unwrap(), 3);
    assert_eq!(ledger.cursor, cursor);
    assert_eq!(ledger.reservation_attempts[low], 2);
    assert_eq!(ledger.unspent_bytes[low], 4 * charge);
    assert_eq!(ledger.granted[low], 4);
    assert!(ledger.requests[low].iter().all(|r| !r.advance));
    for (n, grant) in [first, slots[0], slots[1], slots[2]]
        .into_iter()
        .enumerate()
    {
        assert_eq!(grant.kind().unwrap(), Kind::Grant);
        assert_eq!(grant.sequence, n as u64 + 1);
        let owner = ledger.consume(&grant.with_kind(Kind::Data)).unwrap();
        assert_eq!(owner.scope, GrantScope::Class);
        assert_eq!(pool.class_bytes[low].retained_total(), (4 - n) * charge);
        drop(owner);
        assert_eq!(ledger.source.partition.counts[low].retained_total(), 3 - n);
        assert_eq!(used(&pool.frames.low_decode_scratch), (3 - n) * charge);
        assert_eq!(used(&pool.frames.low), (3 - n) * charge);
        assert_eq!(used(&pool.dispatch.low), (3 - n) * charge);
    }
    assert_eq!(ledger.unspent_bytes[low], 0);
}

#[tokio::test(start_paused = true)]
async fn low_triple_pressure_releases_partial_charges_and_sends_funded_prefix() {
    let low = Class::Low.index();
    let size = MEDIUM_LOW_MIN;
    let charge = size + ENVELOPE_BYTES;
    let mut link = GossipLink::with_bulk_limit(4 * charge);
    let stream = &mut link.receiver;
    let ledger = &mut stream.ledger;
    let pool = Arc::clone(&ledger.source.pool);
    let dispatch = &pool.dispatch.low;
    let held = dispatch
        .try_reserve(dispatch.max_bytes - 2 * charge, false)
        .unwrap();
    for sequence in 1..=4 {
        ledger
            .request(Header::request(stream.binding.incoming, Class::Low, sequence, size).unwrap())
            .unwrap();
    }
    let first = ledger.next_grant().unwrap().unwrap();
    let mut slots = [first; 3];
    assert_eq!(ledger.extend_low_grants(&mut slots).unwrap(), 1);
    assert_eq!(slots[0].sequence, 2);
    assert_eq!(ledger.granted[low], 2);
    assert_eq!(ledger.unspent_bytes[low], 2 * charge);
    assert_eq!(ledger.source.partition.counts[low].retained_total(), 2);
    assert_eq!(pool.class_bytes[low].retained_total(), 2 * charge);
    assert_eq!(used(&pool.frames.low_decode_scratch), 2 * charge);
    assert_eq!(used(&pool.frames.low), 2 * charge);
    drop(held);
    assert_eq!(ledger.extend_low_grants(&mut slots).unwrap(), 2);
    assert_eq!([slots[0].sequence, slots[1].sequence], [3, 4]);
    assert_eq!(ledger.unspent_bytes[low], 4 * charge);
}

#[tokio::test(start_paused = true)]
async fn low_grant_group_stops_at_capacity_small_successor_or_competing_work() {
    let low = Class::Low.index();
    for (blocked, small, competing, ping) in [
        (true, false, false, false),
        (false, true, false, false),
        (false, false, true, false),
        (false, false, false, true),
    ] {
        let mut link = GossipLink::with_bulk_limit(384 * 1024);
        let stream = &mut link.receiver;
        let binding = stream.binding.incoming;
        let mut held = Vec::new();
        if blocked {
            for _ in 1..stream.ledger.source.pool.counts[low] {
                held.push(stream.ledger.source.reserve(Class::Low, 100).unwrap());
            }
        }
        for seq in 1..=3 {
            let size = if small && seq == 2 {
                MEDIUM_LOW_MIN - 1
            } else {
                MEDIUM_LOW_MIN
            };
            stream
                .ledger
                .request(Header::request(binding, Class::Low, seq, size).unwrap())
                .unwrap();
        }
        if competing {
            stream
                .ledger
                .request(Header::request(binding, Class::Lane, 1, 100).unwrap())
                .unwrap();
            stream.ledger.cursor = Class::SCHEDULE
                .iter()
                .position(|c| *c == Class::Low)
                .unwrap();
        }
        if ping {
            stream.request_ping().unwrap();
        }
        stream.schedule(true).unwrap();
        assert_eq!(stream.ledger.granted[low], 1);
        assert_eq!(
            stream.ledger.unspent_bytes[low],
            MEDIUM_LOW_MIN + ENVELOPE_BYTES
        );
        assert_eq!(stream.ledger.granted[Class::Lane.index()], 0);
        assert!(stream.ledger.requests[low][1].reservation.is_none());
        assert_eq!(step(stream).await, None);
        if blocked {
            drop(held);
            assert_eq!(step(stream).await, None);
            assert_eq!(stream.ledger.granted[low], 3);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn idle_controls_take_one_read_without_crossing_a_record_or_granted_body() {
    struct Reads<'a> {
        bytes: &'a [u8],
        calls: usize,
    }
    impl tokio::io::AsyncRead for Reads<'_> {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            self.calls += 1;
            std::pin::Pin::new(&mut self.bytes).poll_read(cx, buf)
        }
    }

    let mut fixture = Fixture::new();
    let s = &mut fixture.stream;
    let request = |n| Header::request(s.binding.incoming, Class::Low, n, 256).unwrap();
    let mut wire = record::seal_record(&s.crypto, &request(1), &[]).unwrap();
    let width = wire.len();
    wire.extend(record::seal_record(&s.crypto, &request(2), &[]).unwrap());
    let mut reads = Reads {
        bytes: &wire,
        calls: 0,
    };
    for expected in [1, 2] {
        reads.calls = 0;
        assert!(
            s.reading
                .advance::<ChaCha20Poly1305>(&mut reads, &mut s.ledger, &s.binding, false)
                .await
                .unwrap()
        );
        assert_eq!(reads.calls, expected);
        assert_eq!(reads.bytes.len(), (2 - expected) * width);
        assert!(s.receive().unwrap().is_none());
        if expected == 1 {
            s.ledger.next_grant().unwrap().unwrap();
        }
    }
}

#[tokio::test(start_paused = true)]
async fn idle_control_retains_partial_tag_across_cancelled_reads() {
    use futures::FutureExt as _;
    let end = 4 + Header::layout().unwrap().frame_len();
    for split in [end, end + 1, end + 17] {
        let mut fixture = Fixture::new();
        let s = &mut fixture.stream;
        let request = Header::request(s.binding.incoming, Class::Low, 1, 256)
            .unwrap()
            .with_kind(Kind::RequestRun);
        let wire = record::seal_record(&s.crypto, &request, &[]).unwrap();
        fixture.remote.write_all(&wire[..split]).await.unwrap();
        // Header alone waits on the first body fragment. With part of the
        // tag in hand the reader must yield immediately to the writer.
        if split > end {
            assert!(s.step().now_or_never().unwrap().unwrap().is_none());
        }
        assert!(s.step().now_or_never().is_none());
        assert_eq!(s.reading.body, wire[end..split]);
        assert_eq!(s.authenticated_records(), 0);
        fixture.remote.write_all(&wire[split..]).await.unwrap();
        assert!(s.step().await.unwrap().is_none());
        assert_eq!(s.authenticated_records(), 1);
        assert_eq!(s.ledger.requests[Class::Low.index()][0].header, request);
    }
}

#[tokio::test(start_paused = true)]
async fn idle_read_rejects_invalid_prefix_and_ungranted_data_before_waiting_for_a_tag() {
    use futures::FutureExt as _;
    for invalid_prefix in [true, false] {
        let mut fixture = Fixture::new();
        let s = &mut fixture.stream;
        let data = Header::request(s.binding.incoming, Class::Low, 1, 256)
            .unwrap()
            .with_kind(Kind::Data);
        let wire = record::seal_record(&s.crypto, &data, &[7; 256]).unwrap();
        let end = 4 + s.reading.layout.frame_len();
        let malformed = if invalid_prefix {
            &[0; 4][..]
        } else {
            &wire[..end]
        };
        fixture.remote.write_all(malformed).await.unwrap();
        assert!(matches!(s.step().now_or_never(), Some(Err(Error::Format))));
        assert!(s.failed && s.reading.body.is_empty());
        assert_eq!(s.authenticated_records(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn collecting_low_requests_resumes_split_prefix_header_and_tag() {
    for split in [2, 12, 4 + Header::layout().unwrap().frame_len() + 1] {
        let mut link = GossipLink::with_bulk_limit(384 * 1024);
        let s = &mut link.receiver;
        let request =
            |n| Header::request(s.binding.incoming, Class::Low, n, MEDIUM_LOW_MIN).unwrap();
        s.ledger.request(request(1)).unwrap();
        s.ledger.next_grant().unwrap().unwrap();
        let second = record::seal_record(&s.crypto, &request(2), &[]).unwrap();
        let third = record::seal_record(&s.crypto, &request(3), &[]).unwrap();
        link.sender.write.write_all(&second).await.unwrap();
        link.sender.write.write_all(&third[..split]).await.unwrap();
        assert_eq!(step(s).await, None);
        assert_eq!(s.authenticated_records(), 1);
        assert_eq!(step(s).await, None);
        assert_eq!(s.ledger.granted[Class::Low.index()], 2);
        link.sender.write.write_all(&third[split..]).await.unwrap();
        assert_eq!(step(s).await, None);
        assert_eq!(s.authenticated_records(), 2);
        assert_eq!(s.ledger.requests[Class::Low.index()].len(), 3);
    }
}

#[tokio::test(start_paused = true)]
async fn collecting_low_requests_defers_data_without_spending_its_grant() {
    let mut link = GossipLink::with_bulk_limit(384 * 1024);
    let s = &mut link.receiver;
    let low = Class::Low.index();
    let value = large(17);
    let frame = norito::encode_canonical(&value).unwrap();
    let first = Header::request(s.binding.incoming, Class::Low, 1, frame.len()).unwrap();
    s.ledger.request(first).unwrap();
    s.ledger.next_grant().unwrap().unwrap();
    let second = Header::request(s.binding.incoming, Class::Low, 2, MEDIUM_LOW_MIN).unwrap();
    let request = record::seal_record(&s.crypto, &second, &[]).unwrap();
    let data = record::seal_record(&s.crypto, &first.with_kind(Kind::Data), &frame).unwrap();
    let end = 4 + s.reading.layout.frame_len();
    link.sender.write.write_all(&request).await.unwrap();
    link.sender.write.write_all(&data[..end]).await.unwrap();
    assert_eq!(step(s).await, None);
    assert_eq!(s.reading.header_read, end);
    assert!(s.reading.reservation.is_none());
    assert!(s.reading.body.is_empty());
    assert_eq!(s.ledger.granted[low], 1);
    assert_eq!(step(s).await, None);
    assert_eq!(s.ledger.granted[low], 2);
    link.sender.write.write_all(&data[end..]).await.unwrap();
    assert_eq!(step(s).await, Some(value));
    assert_eq!(s.ledger.granted[low], 1);
}

#[tokio::test(start_paused = true)]
async fn a_bad_tag_in_a_buffered_request_fences_the_stream_before_reply() {
    let mut link = GossipLink::with_bulk_limit(384 * 1024);
    let s = &mut link.receiver;
    let request = |n| Header::request(s.binding.incoming, Class::Low, n, MEDIUM_LOW_MIN).unwrap();
    s.ledger.request(request(1)).unwrap();
    s.ledger.next_grant().unwrap().unwrap();
    let mut wire = record::seal_controls(
        &s.crypto,
        &s.reading.layout,
        &[request(2), request(3)],
        Vec::new(),
    )
    .unwrap();
    *wire.last_mut().unwrap() ^= 1;
    link.sender.write.write_all(&wire).await.unwrap();
    assert!(s.step().await.is_err());
    assert!(s.failed);
    assert!(s.writing.is_none());
    assert_eq!(s.authenticated_records(), 1);
    assert_eq!(s.ledger.granted[Class::Low.index()], 1);
    assert_eq!(s.ledger.requests[Class::Low.index()].len(), 2);
    assert!(s.step().await.is_err());
}

#[tokio::test(start_paused = true)]
async fn medium_low_requests_still_group_without_ready_data() {
    let mut link = GossipLink::with_bulk_limit(65 * 1024);
    let _first = link.enqueue(LargeGossip(vec![1; 64 * 1024]));
    let _second = link.enqueue(LargeGossip(vec![2; 64 * 1024]));
    assert_eq!(step(&mut link.sender).await, None);
    let queue = &link.sender.queued[Class::Low.index()];
    assert!(queue[0].phase == Phase::Requested);
    assert!(queue[1].phase == Phase::Requested);
}

#[tokio::test(start_paused = true)]
async fn competing_controls_and_small_successors_stop_request_grouping() {
    for (grant, ping, small) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let mut link = GossipLink::with_maximum(16, 20 * 1024);
        let _first = link.enqueue(LargeGossip(vec![1; 17 * 1024]));
        let _second = link.enqueue(if small {
            large(2)
        } else {
            LargeGossip(vec![2; 17 * 1024])
        });
        let low = Class::Low.index();
        if ping {
            link.sender.request_ping().unwrap();
        }
        link.sender.cursor = REQUEST_RANKS[low].trailing_zeros() as usize;
        link.sender.schedule(grant).unwrap();
        assert!(link.sender.queued[low][0].phase == Phase::Requested);
        assert!(link.sender.queued[low][1].phase == Phase::Waiting);
    }
}

impl GossipLink<LargeGossip> {
    fn with_bulk_limit(length: usize) -> Self {
        let make_pool = || {
            let frames = InboundFrameByteBudgets::default();
            assert!(frames.install_protected_sources(HashSet::new()));
            Pool::new(
                frames,
                InboundDispatchByteBudgets::default(),
                16,
                [length; CLASS_COUNT],
            )
            .unwrap()
        };
        let (left, right) = tokio::io::duplex(length + ENVELOPE_BYTES);
        Self {
            sender: Fixture::endpoint(&make_pool(), left, 80, 81),
            receiver: Fixture::endpoint(&make_pool(), right, 81, 80),
        }
    }

    async fn warm(slots: usize) -> Self {
        let mut link = Self::with_maximum(slots, 8192);
        for n in 1..=2 {
            let ack = link.request(large(n), Kind::Request).await;
            link.grant(1).await;
            link.data(large(n), ack).await;
            assert!(link.sender.pending_tail.is_none());
        }
        link
    }

    async fn pair(grants: usize) -> Self {
        let mut link = Self::warm((grants * 2).max(3)).await;
        let ack = link.request(large(3), Kind::RequestRun).await;
        link.grant(grants).await;
        // Time spent waiting to flush Data must not count as idle time.
        link.sender.schedule(false).unwrap();
        tokio::time::advance(TAIL_DELAY * 2).await;
        assert!(link.sender.pending_tail.is_none());
        link.data(large(3), ack).await;
        link
    }

    fn marker(&self) -> Header {
        let sequence = self.receiver.ledger.next[Class::Low.index()] - 1;
        Header::request(
            self.sender.binding.outgoing,
            Class::Low,
            sequence,
            self.sender.last_gossip_len,
        )
        .unwrap()
        .with_kind(Kind::Tail)
    }

    async fn one_idle_tail(&mut self) {
        use futures::FutureExt as _;
        let before = self.receiver.authenticated_records();
        let bytes = self.receiver.ledger.unspent_bytes;
        let counts = self.receiver.ledger.granted;
        let next = self.receiver.ledger.next;
        let start = Instant::now();
        tokio::time::advance(TAIL_DELAY.checked_sub(Duration::from_millis(1)).unwrap()).await;
        assert!(self.sender.step().now_or_never().is_none());
        assert_eq!(step(&mut self.sender).await, None);
        assert!(start.elapsed() >= TAIL_DELAY);
        assert_eq!(step(&mut self.receiver).await, None);
        assert_eq!(self.receiver.authenticated_records(), before);
        assert_eq!(self.receiver.ledger.unspent_bytes, bytes);
        assert_eq!(self.receiver.ledger.granted, counts);
        assert_eq!(self.receiver.ledger.next, next);
        self.assert_quiet().await;
    }

    async fn assert_quiet(&mut self) {
        use futures::FutureExt as _;
        tokio::time::advance(TAIL_DELAY * 2).await;
        assert!(self.sender.step().now_or_never().is_none());
        assert!(self.receiver.step().now_or_never().is_none());
    }

    async fn reject_tail(&mut self, header: Header) {
        let before = self.receiver.authenticated_records();
        let record = record::seal_record(&self.sender.crypto, &header, &[]).unwrap();
        self.sender.write.write_all(&record).await.unwrap();
        assert!(matches!(self.receiver.step().await, Err(Error::Format)));
        assert!(self.receiver.failed);
        assert_eq!(self.receiver.authenticated_records(), before);
    }
}

#[tokio::test(start_paused = true)]
async fn each_run_record_allows_one_idle_tail_without_reply_or_liveness() {
    for count in [2, 4] {
        let mut link = GossipLink::pair(count).await;
        link.one_idle_tail().await;
        for n in 4..(3 + count as u8) {
            let ack = link.enqueue(large(n));
            link.data(large(n), ack).await;
            link.one_idle_tail().await;
        }
        link.reject_tail(link.marker()).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_new_post_supersedes_even_a_due_tail_before_the_advance_flushes() {
    let mut link = GossipLink::pair(2).await;
    tokio::time::advance(TAIL_DELAY * 2).await;
    assert!(link.sender.pending_tail.is_some());
    let ack = link.enqueue(large(4));
    assert!(link.sender.pending_tail.is_none());
    link.data(large(4), ack).await;
    link.one_idle_tail().await;
}

#[tokio::test(start_paused = true)]
async fn only_a_started_marker_can_precede_new_work_on_a_blocked_writer() {
    use futures::FutureExt as _;

    for blocked in [true, false] {
        let mut link = GossipLink::pair(4).await;
        let (mut writer, mut remote) = tokio::io::duplex(1);
        if blocked {
            writer.write_all(&[0]).await.unwrap();
        }
        let original = std::mem::replace(&mut link.sender.write, Box::new(writer));
        tokio::time::advance(TAIL_DELAY * 2).await;
        if blocked {
            assert!(link.sender.step().now_or_never().is_none());
            assert!(link.sender.writing.is_none());
            assert!(link.sender.pending_tail.is_some());
        } else {
            assert_eq!(step(&mut link.sender).await, None);
            assert_eq!(link.sender.writing.as_ref().unwrap().offset, 1);
        }
        let ack = link.enqueue(large(4));
        assert!(link.sender.pending_tail.is_none());
        link.sender.write = original;
        if !blocked {
            // Forward the accepted prefix, then resume at byte two.
            let first = remote.read_u8().await.unwrap();
            link.sender.write.write_all(&[first]).await.unwrap();
            assert_eq!(step(&mut link.sender).await, None);
            assert_eq!(step(&mut link.receiver).await, None);
            assert!(link.receiver.expected_tail.is_none());
        }
        link.data(large(4), ack).await;
    }
}

#[tokio::test(start_paused = true)]
async fn returning_credit_before_ping_supersedes_a_due_tail_and_expires_its_key() {
    let mut link = GossipLink::pair(2).await;
    let stale = link.marker();
    tokio::time::advance(TAIL_DELAY * 2).await;
    link.sender.request_ping().unwrap();
    assert_eq!(step(&mut link.sender).await, None);
    assert_eq!(step(&mut link.receiver).await, None);
    assert_eq!(link.receiver.ledger.granted[Class::Low.index()], 0);
    assert!(link.receiver.expected_tail.is_none());
    assert_eq!(step(&mut link.sender).await, None);
    assert_eq!(step(&mut link.receiver).await, None);
    assert!(link.receiver.pong.is_some());
    assert_eq!(step(&mut link.receiver).await, None);
    assert_eq!(step(&mut link.sender).await, None);
    link.assert_quiet().await;
    link.reject_tail(stale).await;
}

#[tokio::test(start_paused = true)]
async fn a_tail_cannot_substitute_another_sequence_length_or_binding() {
    for field in 0..3 {
        let mut link = GossipLink::pair(2).await;
        let mut marker = link.marker();
        match field {
            0 => marker.sequence += 1,
            1 => marker.plaintext += 1,
            _ => {
                marker = Header::request(
                    [0; 32],
                    Class::Low,
                    marker.sequence,
                    link.sender.last_gossip_len,
                )
                .unwrap()
                .with_kind(Kind::Tail)
            }
        }
        link.reject_tail(marker).await;
    }
}

#[tokio::test(start_paused = true)]
async fn runs_continue_across_grant_delays_but_only_delayed_links_arm_a_tail() {
    let mut link = GossipLink::<LargeGossip>::with_maximum(8, 8192);
    for n in 1..=3 {
        let kind = if n == 3 {
            Kind::RequestRun
        } else {
            Kind::Request
        };
        let ack = link.request(large(n), kind).await;
        assert_eq!(step(&mut link.receiver).await, None);
        tokio::time::advance(Duration::from_millis(1)).await;
        assert_eq!(step(&mut link.sender).await, None);
        link.data(large(n), ack).await;
        assert!(link.sender.pending_tail.is_none());
        link.assert_quiet().await;
    }
    assert_eq!(link.sender.path_delay.path(), record::GossipPath::Unknown);
    for n in 4..=6 {
        let ack = link.enqueue(large(n));
        link.data(large(n), ack).await;
        assert!(link.sender.pending_tail.is_none());
        link.assert_quiet().await;
    }
    assert_eq!(link.sender.authenticated_records(), 3);
    assert_eq!(link.receiver.authenticated_records(), 9);
    assert!(link.sender.advance.is_none());
    assert_eq!(used(&link.receiver.ledger.source.pool.frames.low), 0);

    // One delayed wait leaves the default hint. The isolated requests
    // still qualify for the next run after all advances have been spent.
    let ack = link.request(large(7), Kind::RequestRun).await;
    link.grant(4).await;
    assert_eq!(link.sender.path_delay.path(), record::GossipPath::Unknown);
    link.data(large(7), ack).await;
    for n in 8..=10 {
        let ack = link.enqueue(large(n));
        link.data(large(n), ack).await;
    }
    link.assert_quiet().await;
    let ack = link.request(large(11), Kind::RequestRun).await;
    link.grant(4).await;
    link.data(large(11), ack).await;
    assert_eq!(link.sender.path_delay.path(), record::GossipPath::Delayed);
    assert!(link.sender.pending_tail.is_some());
}

#[tokio::test(start_paused = true)]
async fn sustained_isolated_demand_earns_a_run_despite_variable_grant_waits() {
    let mut link = GossipLink::<LargeGossip>::with_maximum(8, 8192);
    // Changing the grant delay on every exchange must not shift the run
    // boundary. Ten deliveries need only four request/grant exchanges.
    for (n, wait) in [(1, 2), (2, 9), (3, 30), (7, 6)] {
        let kind = if n >= 3 {
            Kind::RequestRun
        } else {
            Kind::Request
        };
        let ack = link.request(large(n), kind).await;
        assert_eq!(step(&mut link.receiver).await, None);
        tokio::time::advance(Duration::from_millis(wait)).await;
        assert_eq!(step(&mut link.sender).await, None);
        link.data(large(n), ack).await;
        if n >= 3 {
            for advance in n + 1..=n + 3 {
                let ack = link.enqueue(large(advance));
                link.data(large(advance), ack).await;
            }
        }
    }
    assert_eq!(link.sender.authenticated_records(), 4);
    assert_eq!(link.receiver.authenticated_records(), 14);
    assert_eq!(used(&link.receiver.ledger.source.pool.frames.low), 0);
    link.assert_quiet().await;
    link.sender.request_ping().unwrap();
    let _ack = link.enqueue(large(11));
    let next = &link.sender.queued[Class::Low.index()][0];
    assert_eq!(next.header.kind().unwrap(), Kind::Request);
}

#[tokio::test(start_paused = true)]
async fn isolated_request_count_resets_on_changed_or_queued_demand() {
    for next in [Gossip::Restricted(3), Gossip::Larger(3), Gossip::Public(3)] {
        let mut link = GossipLink::new(8);
        for n in 1..=2 {
            let value = Gossip::Public(n);
            let ack = link.request(value, Kind::Request).await;
            assert_eq!(step(&mut link.receiver).await, None);
            tokio::time::advance(Duration::from_millis(8)).await;
            assert_eq!(step(&mut link.sender).await, None);
            link.data(value, ack).await;
        }
        let _third = link.enqueue(next);
        let queue = &link.sender.queued[Class::Low.index()];
        if next == Gossip::Public(3) {
            assert_eq!(queue[0].header.kind().unwrap(), Kind::RequestRun);
            let _fourth = link.enqueue(Gossip::Public(4));
            assert_eq!(link.sender.isolated_requests, 0);
        } else {
            assert_eq!(queue[0].header.kind().unwrap(), Kind::Request);
            assert!(link.sender.isolated_requests <= 1);
        }
        assert_eq!(step(&mut link.sender).await, None);
        assert_eq!(step(&mut link.receiver).await, None);
        let req = &link.receiver.ledger.requests[Class::Low.index()][0];
        assert_eq!(req.header.kind().unwrap(), Kind::Request);
    }
}

#[tokio::test(start_paused = true)]
async fn a_short_link_backlog_still_schedules_ordinary_requests() {
    let mut link = GossipLink::new(8);
    for n in 1..=2 {
        let ack = link.request(Gossip::Public(n), Kind::Request).await;
        assert_eq!(step(&mut link.receiver).await, None);
        assert_eq!(step(&mut link.sender).await, None);
        link.data(Gossip::Public(n), ack).await;
    }
    let i = Class::Low.index();
    let _third = link.enqueue(Gossip::Public(3));
    assert_eq!(
        link.sender.queued[i][0].header.kind().unwrap(),
        Kind::RequestRun
    );
    let _fourth = link.enqueue(Gossip::Public(4));
    assert_eq!(step(&mut link.sender).await, None);
    assert_eq!(step(&mut link.receiver).await, None);
    assert_eq!(
        link.receiver.ledger.requests[i][0].header.kind().unwrap(),
        Kind::Request
    );
    assert_eq!(
        link.sender.queued[i][1].header.kind().unwrap(),
        Kind::Request
    );
    assert!(link.sender.pending_tail.is_none());
}

#[tokio::test(start_paused = true)]
async fn ordinary_and_downgraded_grants_neither_send_nor_authorize_a_tail() {
    let mut local = GossipLink::<LargeGossip>::with_maximum(4, 8192);
    for n in 1..=2 {
        let ack = local.request(large(n), Kind::Request).await;
        assert_eq!(step(&mut local.receiver).await, None);
        // The first two requests are ordinary even on a short path.
        tokio::time::advance(Duration::from_millis(4)).await;
        assert_eq!(step(&mut local.sender).await, None);
        local.data(large(n), ack).await;
    }
    assert_eq!(local.sender.path_delay.path(), record::GossipPath::Unknown);
    for mut link in [local, GossipLink::pair(1).await] {
        link.assert_quiet().await;
        link.reject_tail(link.marker()).await;
    }
}

#[tokio::test(start_paused = true)]
async fn queued_work_at_paired_flush_keeps_the_next_request_and_skips_the_tail() {
    let mut link = GossipLink::warm(4).await;
    let third = link.request(large(3), Kind::RequestRun).await;
    link.grant(2).await;
    let fourth = link.enqueue(large(4));
    link.data(large(3), third).await;
    assert!(link.sender.pending_tail.is_none());
    tokio::time::advance(TAIL_DELAY * 2).await;
    assert_eq!(step(&mut link.sender).await, None);
    assert_eq!(step(&mut link.receiver).await, None);
    let pending = &link.receiver.ledger.requests[Class::Low.index()];
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].header.kind().unwrap(), Kind::Request);
    link.grant(1).await;
    link.data(large(4), fourth).await;
    link.assert_quiet().await;
}

#[test]
fn ready_ranks_match_the_linear_weighted_schedule_for_every_cursor() {
    const PING: usize = Class::SCHEDULE.len() * 3;
    const RANKS: usize = PING + 2;

    // A FIFO can have both a granted head and a waiting suffix. Exercise
    // all four states per class and every independent control combination.
    for bits in 0..1_usize << (2 * Class::COUNT) {
        let queues = std::array::from_fn(|i| {
            let state = bits >> (2 * i);
            (state & 1 != 0, state & 2 != 0)
        });
        for (ping, pong) in [(false, false), (true, false), (false, true), (true, true)] {
            let without_grants = ready_ranks(&queues, false, ping, pong);
            let with_grants = ready_ranks(&queues, true, ping, pong);
            // All grant ranks share one ledger. A blocked attempt must leave
            // precisely the choices of a pass without a grant candidate.
            assert_eq!(with_grants & !GRANT_RANKS, without_grants);
            for (grants, ready) in [(false, without_grants), (true, with_grants)] {
                for cursor in 0..RANKS {
                    let expected = (cursor..RANKS).chain(0..cursor).find(|&rank| {
                        if rank >= PING {
                            return if rank == PING { ping } else { pong };
                        }
                        let (request, data) = queues[Class::SCHEDULE[rank / 3].index()];
                        match rank % 3 {
                            0 => request,
                            1 => data,
                            _ => grants,
                        }
                    });
                    assert_eq!(
                        next_ready_rank(ready, cursor),
                        expected,
                        "cursor {cursor}, queues {queues:?}, grants {grants}, ping {ping}, pong {pong}"
                    );
                }
            }
        }
    }
}
