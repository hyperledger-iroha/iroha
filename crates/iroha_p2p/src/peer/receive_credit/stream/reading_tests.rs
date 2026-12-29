//! Incremental reads of granted ciphertext and fixed control records.
use super::super::tests::{crypto, peer, pool, pool_with_maximum};
use super::*;
use futures::FutureExt as _;
use iroha_crypto::encryption::ChaCha20Poly1305;

#[test]
fn reader_accepts_only_alignment_funded_by_the_envelope() {
    for alignment in [1, 8, 64, 512] {
        assert!(Reading::new(alignment, MAX_CRYPTO_OVERHEAD).is_ok());
    }
    for alignment in [0, 3, 1024] {
        assert!(matches!(
            Reading::new(alignment, MAX_CRYPTO_OVERHEAD),
            Err(Error::Format)
        ));
    }
    assert!(matches!(
        Reading::new(1, MAX_CRYPTO_OVERHEAD + 1),
        Err(Error::Format)
    ));
}

#[tokio::test]
async fn buffered_data_needs_two_reads_and_the_following_idle_ping_needs_one() {
    struct Input<'a> {
        bytes: &'a [u8],
        reads: Vec<usize>,
    }
    impl AsyncRead for Input<'_> {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            self.reads.push(buf.remaining());
            std::pin::Pin::new(&mut self.bytes).poll_read(cx, buf)
        }
    }

    let overhead = record::encrypted_len::<ChaCha20Poly1305>(0).unwrap();
    let mut reading = Reading::new(8, overhead).unwrap();
    let binding = Binding {
        incoming: [1; 32],
        outgoing: [2; 32],
    };
    let cipher = crypto();
    let plaintext = [0x31; 4096];
    let pool = pool_with_maximum(3, plaintext.len());
    let mut ledger = Ledger::new(pool.bind(peer(41).id()).unwrap());
    let request = Header::request(binding.incoming, Class::Low, 1, plaintext.len()).unwrap();
    ledger.request(request).unwrap();
    let data = ledger.next_grant().unwrap().unwrap().with_kind(Kind::Data);
    let ping = Header::ping(binding.incoming, 1).unwrap();
    let mut wire = record::seal_record(&cipher, &data, &plaintext).unwrap();
    let next = record::seal_record(&cipher, &ping, &[]).unwrap();
    wire.extend_from_slice(&next);
    let mut input = Input {
        bytes: &wire,
        reads: Vec::new(),
    };
    for header in [data, ping] {
        assert!(
            reading
                .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
                .await
                .unwrap()
        );
        assert_eq!(reading.parsed, Some(header));
        let prefix_and_header = 4 + header.bytes().unwrap().len();
        if header == data {
            assert_eq!(input.reads, [prefix_and_header, plaintext.len() + overhead]);
            assert_eq!(input.bytes, next.as_slice());
        } else {
            assert_eq!(input.reads, [prefix_and_header + overhead]);
        }
        input.reads.clear();
        reading.reset();
    }
    assert!(input.bytes.is_empty());
}

struct Fragmented<'a> {
    bytes: &'a [u8],
    polls: usize,
    chunk: usize,
    pending_at: Option<usize>,
}
impl AsyncRead for Fragmented<'_> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.polls += 1;
        if self.pending_at == Some(self.polls) {
            cx.waker().wake_by_ref();
            return std::task::Poll::Pending;
        }
        let n = self.chunk.min(buf.remaining()).min(self.bytes.len());
        buf.put_slice(&self.bytes[..n]);
        self.bytes = &self.bytes[n..];
        std::task::Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn ready_fragments_share_one_grant_and_stop_at_budget_pending_or_record_end() {
    const CHUNK: usize = 512;
    let overhead = record::encrypted_len::<ChaCha20Poly1305>(0).unwrap();
    let mut reading = Reading::new(8, overhead).unwrap();
    let binding = Binding {
        incoming: [1; 32],
        outgoing: [2; 32],
    };
    let cipher = crypto();
    let plaintext = vec![0x31; CHUNK * 8];
    let pool = pool_with_maximum(3, plaintext.len());
    let mut ledger = Ledger::new(pool.bind(peer(41).id()).unwrap());
    let request = Header::request(binding.incoming, Class::Low, 1, plaintext.len()).unwrap();
    ledger.request(request).unwrap();
    let data = ledger.next_grant().unwrap().unwrap().with_kind(Kind::Data);
    let mut wire = record::seal_record(&cipher, &data, &plaintext).unwrap();
    let next =
        record::seal_record(&cipher, &Header::ping(binding.incoming, 1).unwrap(), &[]).unwrap();
    wire.extend_from_slice(&next);
    let mut input = Fragmented {
        bytes: &wire,
        polls: 0,
        chunk: CHUNK,
        // One header, four ready body fragments, one more, then a stall.
        pending_at: Some(7),
    };
    for (polls, chunks) in [(5, 4), (7, 5)] {
        let complete = reading
            .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
            .now_or_never()
            .expect("a partial read must return control to the writer")
            .unwrap();
        assert!(!complete);
        assert_eq!(input.polls, polls);
        assert_eq!(reading.body.len() - reading.body_start, chunks * CHUNK);
        assert!(reading.reservation.is_some());
        assert!(ledger.requests[Class::Low.index()].is_empty());
    }
    assert!(
        reading
            .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
            .await
            .unwrap()
    );
    assert_eq!(input.bytes, next);
    let opened = record::open(
        &cipher,
        &data.bytes().unwrap(),
        &mut reading.body[reading.body_start..],
    )
    .unwrap();
    assert_eq!(opened, plaintext);
}

#[tokio::test]
async fn bulk_low_reader_finishes_eight_ready_fragments_but_never_waits_for_more() {
    const FRAGMENT: usize = 16 * 1024;
    const SIZE: usize = 256 * 1024;
    let overhead = record::encrypted_len::<ChaCha20Poly1305>(0).unwrap();
    let binding = Binding {
        incoming: [1; 32],
        outgoing: [2; 32],
    };
    let cipher = crypto();
    let frames = InboundFrameByteBudgets::new(256 * 1024, 2 * 1024 * 1024, 256 * 1024, 2).unwrap();
    assert!(frames.install_protected_sources(HashSet::new()));
    let mut maximum = [1024; CLASS_COUNT];
    maximum[Class::Low.index()] = SIZE;
    let pool = Pool::new(
        frames,
        InboundDispatchByteBudgets::new(256 * 1024, 2 * 1024 * 1024, 4096).unwrap(),
        8,
        maximum,
    )
    .unwrap();
    let next =
        record::seal_record(&cipher, &Header::ping(binding.incoming, 1).unwrap(), &[]).unwrap();
    for (fragments, pending_at, writer_pending, first_turn) in [
        (8, None, false, 8),
        (9, None, false, 8),
        (8, Some(6), false, 4),
        (8, None, true, 4),
    ] {
        let mut reading = Reading::new(8, overhead).unwrap();
        let mut ledger = Ledger::new(pool.bind(peer(41).id()).unwrap());
        ledger
            .request(Header::request(binding.incoming, Class::Low, 1, SIZE).unwrap())
            .unwrap();
        let mut data = ledger.next_grant().unwrap().unwrap().with_kind(Kind::Data);
        // Simulate a prior equal-length grant with a smaller wire extent.
        // Its buffer must be released before the new body can grow.
        let grant = ledger.requests[Class::Low.index()][0]
            .reservation
            .as_mut()
            .unwrap();
        grant.wire_buffer = Vec::with_capacity(FRAGMENT * 2);
        // Only the transport is under test. Verify the sealed bytes directly
        // before any decompression, including a pending fifth fragment.
        let stored = vec![0x31; FRAGMENT * fragments - overhead];
        data.zstd_len = u32::try_from(stored.len()).unwrap();
        let mut wire = record::seal_record(&cipher, &data, &stored).unwrap();
        wire.extend_from_slice(&next);
        let mut input = Fragmented {
            bytes: &wire,
            polls: 0,
            chunk: FRAGMENT,
            pending_at,
        };
        let complete = reading
            .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, writer_pending)
            .now_or_never()
            .expect("a pending follow-up read must yield to the writer")
            .unwrap();
        assert_eq!(complete, fragments == first_turn);
        assert_eq!(
            reading.body.len() - reading.body_start,
            first_turn * FRAGMENT
        );
        assert_eq!(
            input.polls,
            1 + first_turn + usize::from(pending_at.is_some())
        );
        let grant = reading.reservation.as_ref().unwrap();
        assert_eq!(grant.wire_buffer.capacity(), 0);
        let needed = fragments * FRAGMENT + reading.payload_align - 1;
        assert_eq!(reading.body.capacity(), needed.next_multiple_of(1024));
        assert!(reading.body.capacity() <= grant.plaintext + ENVELOPE_BYTES);
        assert!(ledger.requests[Class::Low.index()].is_empty());
        if !complete {
            assert!(
                reading
                    .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
                    .await
                    .unwrap()
            );
        }
        assert_eq!(input.bytes, next);
        let opened = record::open(
            &cipher,
            &data.bytes().unwrap(),
            &mut reading.body[reading.body_start..],
        )
        .unwrap();
        assert_eq!(opened, stored);
    }
}

#[tokio::test]
async fn large_wire_storage_only_grows_for_an_equal_funded_successor() {
    const SIZE: usize = 64 * 1024;
    let overhead = record::encrypted_len::<ChaCha20Poly1305>(0).unwrap();
    let binding = Binding {
        incoming: [1; 32],
        outgoing: [2; 32],
    };
    let cipher = crypto();
    let frames = InboundFrameByteBudgets::new(256 * 1024, 4 * 1024 * 1024, 256 * 1024, 2).unwrap();
    assert!(frames.install_protected_sources(HashSet::new()));
    let mut maximum = [1024; CLASS_COUNT];
    maximum[Class::Low.index()] = 4 * SIZE;
    let pool = Pool::new(
        frames,
        InboundDispatchByteBudgets::new(256 * 1024, 4 * 1024 * 1024, 4096).unwrap(),
        8,
        maximum,
    )
    .unwrap();
    for (size, next_size, funded, reuse) in [
        (SIZE, SIZE, false, false),
        (SIZE, SIZE + 1, true, false),
        (SIZE - 1, SIZE - 1, true, false),
        (2 * SIZE, 2 * SIZE, true, true),
        (4 * SIZE, 4 * SIZE, true, true),
        (SIZE, SIZE, true, true),
    ] {
        let mut reading = Reading::new(8, overhead).unwrap();
        let mut ledger = Ledger::new(pool.bind(peer(41).id()).unwrap());
        for (seq, length) in [(1, size), (2, next_size)] {
            ledger
                .request(Header::request(binding.incoming, Class::Low, seq, length).unwrap())
                .unwrap();
        }
        let first = ledger.next_grant().unwrap().unwrap();
        let second = funded.then(|| ledger.next_grant().unwrap().unwrap());
        // Two different extents cross the 30 KiB allocation boundary.
        // Only the sealed transport bytes are under test here.
        let mut allocation = None;
        for (grant, kib) in [(Some(first), 29), (second, 31)] {
            let Some(grant) = grant else { break };
            let mut data = grant.with_kind(Kind::Data);
            let stored = vec![0x31; kib * 1024];
            data.zstd_len = u32::try_from(stored.len()).unwrap();
            let wire = record::seal_record(&cipher, &data, &stored).unwrap();
            let mut input = wire.as_slice();
            assert!(
                reading
                    .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
                    .await
                    .unwrap()
            );
            assert!(input.is_empty());
            assert_eq!(
                reading.body.capacity(),
                if reuse { 32 * 1024 } else { 30 * 1024 }
            );
            assert!(reading.body.capacity() <= size + ENVELOPE_BYTES);
            assert_eq!(
                *allocation.get_or_insert(reading.body.as_ptr()),
                reading.body.as_ptr()
            );
            assert_eq!(
                record::open(
                    &cipher,
                    &data.bytes().unwrap(),
                    &mut reading.body[reading.body_start..]
                )
                .unwrap(),
                stored
            );
            if !reuse {
                break;
            }
            if let Some(next) = ledger.low_storage_successor(data.plaintext) {
                reading.body.clear();
                next.wire_buffer = std::mem::take(&mut reading.body);
            }
            reading.reset();
        }
    }
}

#[tokio::test]
async fn control_storage_survives_partial_large_reads_and_grant_handoff() {
    let overhead = record::encrypted_len::<ChaCha20Poly1305>(0).unwrap();
    let mut reading = Reading::new(8, overhead).unwrap();
    let binding = Binding {
        incoming: [1; 32],
        outgoing: [2; 32],
    };
    let cipher = crypto();
    let payload = vec![0x31; 20 * 1024];
    let pool = super::super::tests::pool_with_sources(16, payload.len(), 1);
    let mut ledger = Ledger::new(pool.bind(peer(41).id()).unwrap());
    let low = Class::Low.index();
    let mut records = Vec::new();
    for seq in 1..=2 {
        let request = Header::request(binding.incoming, Class::Low, seq, payload.len()).unwrap();
        ledger.request(request).unwrap();
        let data = ledger.next_grant().unwrap().unwrap().with_kind(Kind::Data);
        records.push(data);
    }
    let mut control = None;
    let mut large = None;
    for data in records {
        let ping = Header::ping(binding.incoming, data.sequence).unwrap();
        let wire = record::seal_record(&cipher, &ping, &[]).unwrap();
        let mut input = wire.as_slice();
        assert!(
            reading
                .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
                .await
                .unwrap()
        );
        assert!(input.is_empty());
        assert_eq!(reading.body.len(), overhead);
        assert!(reading.body.capacity() <= MAX_CRYPTO_OVERHEAD);
        let ptr = *control.get_or_insert(reading.body.as_ptr());
        assert_eq!(reading.body.as_ptr(), ptr);
        assert!(
            record::open(&cipher, &ping.bytes().unwrap(), &mut reading.body)
                .unwrap()
                .is_empty()
        );
        reading.reset();

        let wire = record::seal_record(&cipher, &data, &payload).unwrap();
        let mut input = Fragmented {
            bytes: &wire,
            polls: 0,
            chunk: wire.len(),
            pending_at: Some(2),
        };
        // Cancel after the header spends its grant, before any body byte.
        assert!(
            reading
                .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
                .now_or_never()
                .is_none()
        );
        assert_eq!(reading.parked_control.as_ptr(), ptr);
        assert!(reading.parked_control.is_empty());
        assert!(
            reading
                .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
                .await
                .unwrap()
        );
        assert!(input.bytes.is_empty());
        let allocation = reading.body.as_ptr();
        assert_eq!(*large.get_or_insert(allocation), allocation);
        let sealed = &mut reading.body[reading.body_start..];
        assert_eq!(
            record::open(&cipher, &data.bytes().unwrap(), sealed).unwrap(),
            payload
        );
        // Transfer the first body to a funded successor. Drop the last one.
        if let Some(next) = ledger.requests[low].front_mut() {
            reading.body.clear();
            next.reservation.as_mut().unwrap().wire_buffer = std::mem::take(&mut reading.body);
        }
        reading.reset();
        assert_eq!(reading.body.as_ptr(), ptr);
        assert!(reading.body.is_empty());
        assert_eq!(reading.parked_control.capacity(), 0);
    }
}

#[tokio::test]
async fn invalid_header_length_fails_on_the_fourth_prefix_byte() {
    let overhead = record::encrypted_len::<ChaCha20Poly1305>(0).unwrap();
    let mut ledger = Ledger::new(pool(3).bind(peer(42).id()).unwrap());
    let binding = Binding {
        incoming: [1; 32],
        outgoing: [2; 32],
    };
    let canonical = u32::try_from(Header::layout().unwrap().frame_len()).unwrap();
    let ping = Header::ping(binding.incoming, 1).unwrap();
    let mut buffered = record::seal_record(&crypto(), &ping, &[]).unwrap();
    let next = buffered.clone();
    buffered.extend_from_slice(&next);
    let mut funded = Ledger::new(pool(3).bind(peer(43).id()).unwrap());
    funded
        .request(Header::request(binding.incoming, Class::Low, 1, 256).unwrap())
        .unwrap();
    funded.next_grant().unwrap().unwrap();
    for length in [0, canonical - 1, canonical + 1, u32::MAX] {
        let prefix = length.to_be_bytes();
        buffered[..4].copy_from_slice(&prefix);
        // The bad prefix cannot increase the read limit or allocate a body.
        // With an unspent grant even the fixed control suffix stays unread.
        for (state, remaining) in [
            (&mut ledger, next.len()),
            (&mut funded, next.len() + overhead),
        ] {
            let mut input = buffered.as_slice();
            let mut reading = Reading::new(8, overhead).unwrap();
            assert!(matches!(
                reading
                    .advance::<ChaCha20Poly1305>(&mut input, state, &binding, false)
                    .await,
                Err(Error::Format)
            ));
            assert_eq!(input, &buffered[buffered.len() - remaining..]);
            assert_eq!(reading.body.capacity(), 0);
        }
        for split in 0..4 {
            let mut reading = Reading::new(8, overhead).unwrap();
            let (mut first, mut last) = prefix.split_at(split);
            if split > 0 {
                assert!(
                    !reading
                        .advance::<ChaCha20Poly1305>(&mut first, &mut ledger, &binding, false)
                        .await
                        .unwrap()
                );
            }
            assert!(matches!(
                reading
                    .advance::<ChaCha20Poly1305>(&mut last, &mut ledger, &binding, false)
                    .await,
                Err(Error::Format)
            ));
            assert!(last.is_empty());
            assert_eq!(reading.body.capacity(), 0);
        }
    }
}

#[tokio::test]
async fn partial_granted_body_resumes_without_consuming_the_next_record() {
    let mut reading =
        Reading::new(64, record::encrypted_len::<ChaCha20Poly1305>(0).unwrap()).unwrap();
    let mut ledger = Ledger::new(pool(3).bind(peer(37).id()).unwrap());
    let binding = Binding {
        incoming: [1; 32],
        outgoing: [2; 32],
    };
    let cipher = crypto();
    let plaintext = [0xa5; 900];
    let request = Header::request(binding.incoming, Class::Payload, 1, plaintext.len()).unwrap();
    ledger.request(request).unwrap();
    let data = ledger.next_grant().unwrap().unwrap().with_kind(Kind::Data);
    let (header, sealed) = record::seal(&cipher, &data, &plaintext).unwrap();
    let ping = Header::ping(binding.incoming, 1).unwrap();
    let next_record = record::seal_record(&cipher, &ping, &[]).unwrap();
    let (mut writer, mut input) = tokio::io::duplex(4096);
    let prefix = u32::try_from(header.len()).unwrap().to_be_bytes();
    writer.write_all(&prefix[..2]).await.unwrap();
    assert!(
        !reading
            .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
            .await
            .unwrap()
    );
    assert!(
        reading
            .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
            .now_or_never()
            .is_none()
    );
    writer.write_all(&prefix[2..]).await.unwrap();
    writer.write_all(&header[..5]).await.unwrap();
    assert!(
        !reading
            .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
            .await
            .unwrap()
    );
    assert!(
        reading
            .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
            .now_or_never()
            .is_none()
    );
    assert_eq!(reading.body.capacity(), 0);
    assert!(
        ledger.requests[Class::Payload.index()][0]
            .reservation
            .is_some()
    );
    writer.write_all(&header[5..]).await.unwrap();

    // Cancel when the buffered header has spent its grant but no body has arrived.
    assert!(
        reading
            .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
            .now_or_never()
            .is_none()
    );
    assert!(reading.reservation.is_some());
    assert_eq!(reading.body.len(), reading.body_start);
    let allocation = reading.body.as_ptr();
    let split = 7;
    writer.write_all(&sealed[..split]).await.unwrap();
    assert!(
        !reading
            .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
            .await
            .unwrap()
    );
    assert_eq!(&reading.body[reading.body_start..], &sealed[..split]);
    assert!(
        reading
            .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
            .now_or_never()
            .is_none()
    );

    writer.write_all(&sealed[split..]).await.unwrap();
    writer.write_all(&next_record).await.unwrap();
    assert!(
        reading
            .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
            .await
            .unwrap()
    );
    assert_eq!(reading.body.as_ptr(), allocation);
    let opened = record::open(&cipher, &header, &mut reading.body[reading.body_start..]).unwrap();
    assert_eq!(opened.as_ptr() as usize % 64, 0);
    assert_eq!(opened, plaintext);
    reading.reset();

    // All three parts of the buffered Ping finish in one reader turn.
    assert!(
        reading
            .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
            .await
            .unwrap()
    );
    assert_eq!(reading.parsed, Some(ping));
    assert_eq!(reading.body.as_ptr(), allocation);
    assert!(
        record::open(
            &cipher,
            &reading.prefixed_header[4..reading.header_read],
            &mut reading.body[reading.body_start..]
        )
        .unwrap()
        .is_empty()
    );
}

#[tokio::test]
async fn data_without_an_exact_grant_is_refused_before_body_allocation() {
    let mut reading =
        Reading::new(8, record::encrypted_len::<ChaCha20Poly1305>(0).unwrap()).unwrap();
    let mut ledger = Ledger::new(pool(3).bind(peer(38).id()).unwrap());
    let binding = Binding {
        incoming: [1; 32],
        outgoing: [2; 32],
    };
    let cipher = crypto();
    let payload = [1; 512];
    let granted = Header::request(binding.incoming, Class::Lane, 1, payload.len() - 1).unwrap();
    ledger.request(granted).unwrap();
    let grant = ledger.next_grant().unwrap().unwrap();
    let data = Header::request(binding.incoming, Class::Lane, 1, payload.len())
        .unwrap()
        .with_kind(Kind::Data);
    let wire = record::seal_record(&cipher, &data, &payload).unwrap();
    let mut input = wire.as_slice();
    assert!(matches!(
        reading
            .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
            .await,
        Err(Error::Format)
    ));
    assert_eq!(
        input.len(),
        record::encrypted_len::<ChaCha20Poly1305>(payload.len()).unwrap()
    );
    assert_eq!(reading.body.capacity(), 0);
    let head = &ledger.requests[Class::Lane.index()][0];
    assert_eq!(head.header.with_kind(Kind::Grant), grant);
    assert!(head.reservation.is_some());
}

#[tokio::test]
async fn reset_keeps_storage_only_through_the_retention_limit() {
    let overhead = record::encrypted_len::<ChaCha20Poly1305>(0).unwrap();
    let mut reading = Reading::new(1, overhead).unwrap();
    let frames = InboundFrameByteBudgets::new(256 * 1024, 128 * 1024, 256 * 1024, 2).unwrap();
    assert!(frames.install_protected_sources(HashSet::new()));
    let mut maximum = [1024; CLASS_COUNT];
    maximum[Class::Payload.index()] = RETAINED_RECEIVE_BYTES;
    let pool = Pool::new(
        frames,
        InboundDispatchByteBudgets::new(256 * 1024, 128 * 1024, 4096).unwrap(),
        3,
        maximum,
    )
    .unwrap();
    let mut ledger = Ledger::new(pool.bind(peer(39).id()).unwrap());
    let binding = Binding {
        incoming: [1; 32],
        outgoing: [2; 32],
    };
    let cipher = crypto();
    for (sequence, size) in [(1, RETAINED_RECEIVE_BYTES), (2, RETAINED_RECEIVE_BYTES + 1)] {
        let plaintext = vec![0x31; size - overhead];
        let request =
            Header::request(binding.incoming, Class::Payload, sequence, plaintext.len()).unwrap();
        ledger.request(request).unwrap();
        let data = ledger.next_grant().unwrap().unwrap().with_kind(Kind::Data);
        let wire = record::seal_record(&cipher, &data, &plaintext).unwrap();
        let mut input = wire.as_slice();
        assert!(
            reading
                .advance::<ChaCha20Poly1305>(&mut input, &mut ledger, &binding, false)
                .await
                .unwrap()
        );
        assert!(input.is_empty());
        assert_eq!(reading.body.len(), size);
        assert_eq!(reading.body.capacity(), size);
        reading.reset();
        assert!(reading.body.is_empty());
        if size == RETAINED_RECEIVE_BYTES {
            assert_eq!(reading.body.capacity(), RETAINED_RECEIVE_BYTES);
        } else {
            assert_eq!(reading.body.capacity(), 0);
        }
    }
}

#[tokio::test]
async fn eof_during_granted_body_fences_stream_before_authentication() {
    use crate::network::admission_class_tests::AdmissionFixture;

    let pool = pool(3);
    let peer = peer(40);
    let (mut remote, transport) = tokio::io::duplex(4096);
    let (read, write) = tokio::io::split(transport);
    let mut stream = CreditStream::<ChaCha20Poly1305, AdmissionFixture>::new(
        negotiation::OwnedTransport {
            read: Box::new(read),
            write: Box::new(write),
            source: pool.bind(peer.id()).unwrap(),
        },
        Binding {
            incoming: [1; 32],
            outgoing: [2; 32],
        },
        crypto(),
        peer,
        101,
        CreditStreamConfig {
            caps: crate::network::TopicFrameCaps::uniform(1024),
            maximum: [1024; CLASS_COUNT],
            limits: OutboundFrameQueueLimits::new_with_progress_reserve(
                256 * 1024,
                128 * 1024,
                256 * 1024,
                32,
                32,
            ),
            idle_timeout: Duration::from_secs(20),
        },
    )
    .unwrap();
    let mut plaintext = Vec::new();
    run::receive_credit_encode(&AdmissionFixture::Payload(11), &mut plaintext).unwrap();
    let request =
        Header::request(stream.binding.incoming, Class::Payload, 1, plaintext.len()).unwrap();
    stream.ledger.request(request).unwrap();
    let data = stream
        .ledger
        .next_grant()
        .unwrap()
        .unwrap()
        .with_kind(Kind::Data);
    let record = record::seal_record(&stream.crypto, &data, &plaintext).unwrap();
    remote.write_all(&record[..record.len() - 1]).await.unwrap();
    drop(remote);

    let error = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match stream.step().await {
                Ok(None) => {}
                Ok(Some(_)) => panic!("delivered a truncated record"),
                Err(error) => break error,
            }
        }
    })
    .await
    .expect("closed transport must report EOF");
    assert!(matches!(error, Error::ConnectionResetByPeer));
    assert!(stream.reading.reservation.is_some());
    assert_eq!(stream.reading.body.len() + 1, stream.reading.body_end);
    assert_eq!(stream.authenticated_records(), 0);
    assert!(matches!(stream.step().await, Err(Error::Format)));
}
