//! Native ownership, canonical framing and partial-I/O regressions.
use super::*;
use crate::ClassifyAdmission;
use crate::network::admission_class_tests::AdmissionFixture as Fixture;
use iroha_crypto::{Algorithm, KeyPair, encryption::ChaCha20Poly1305};
use iroha_model_base::peer::Peer;
use stream::CreditStream;

type Cipher = ChaCha20Poly1305;
fn key(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::BlsNormal).unwrap()
}
pub(super) fn peer(seed: u8) -> Peer {
    Peer::new(
        "127.0.0.1:1337".parse().unwrap(),
        key(seed).public_key().clone(),
    )
}
pub(super) fn pool(count: usize) -> Arc<Pool> {
    pool_with_maximum(count, 1024)
}
pub(super) fn pool_with_maximum(count: usize, maximum: usize) -> Arc<Pool> {
    pool_with_sources(count, maximum, 2)
}
pub(super) fn pool_with_sources(count: usize, maximum: usize, sources: usize) -> Arc<Pool> {
    let frames = InboundFrameByteBudgets::new(256 * 1024, 128 * 1024, 256 * 1024, sources).unwrap();
    assert!(frames.install_protected_sources(HashSet::new()));
    Pool::new(
        frames,
        InboundDispatchByteBudgets::new(256 * 1024, 128 * 1024, 4096).unwrap(),
        count,
        [maximum; CLASS_COUNT],
    )
    .unwrap()
}
pub(super) fn used(budget: &SharedByteBudget) -> usize {
    budget.state.lock().unwrap().retained.total
}
pub(super) fn crypto() -> cryptographer::Cryptographer<Cipher> {
    cryptographer::Cryptographer::new_with_raw_key_bytes(&[19; 32]).unwrap()
}
fn request(binding: [u8; 32], class: Class, sequence: u64) -> Header {
    Header::request(binding, class, sequence, 200).unwrap()
}

#[test]
fn credit_geometry_preserves_all_count_and_byte_ceilings() {
    let p = pool(7);
    assert_eq!(p.counts[1..Class::HIGH.len()].iter().sum::<usize>(), 7);
    assert_eq!(p.counts[0], 7);
    assert_eq!(p.counts[Class::HIGH.len()..].iter().sum::<usize>(), 7);
    assert!(p.counts.iter().all(|n| *n > 0));
    assert!(
        p.class_bytes[..Class::HIGH.len()]
            .iter()
            .map(|b| b.max_bytes)
            .sum::<usize>()
            <= p.frames.high.max_bytes
    );
    assert_eq!(
        p.fallback[..Class::HIGH.len()].iter().sum::<usize>() + CONTROL_BYTES,
        p.frames.progress_reserve_bytes_per_peer
    );
    assert!(Pool::new(p.frames.clone(), p.dispatch.clone(), 2, [1024; CLASS_COUNT]).is_err());
    assert!(
        Pool::new(
            p.frames.clone(),
            p.dispatch.clone(),
            7,
            [usize::MAX; CLASS_COUNT]
        )
        .is_err()
    );
}

#[test]
fn private_geometry_exposes_reduced_maximum_and_rejects_unfunded_safety_frames() {
    let p = pool(3);
    let expected = p.fallback[Class::Safety.index()] / 3 - ENVELOPE_BYTES;
    assert_eq!(p.private_maximum(Class::Safety), Some(expected));
    assert!(expected < p.frames.progress_reserve_bytes_per_peer / 3);
    assert_eq!(p.private_maximum(Class::Low), None);
    // Use a new pool so this checks admission, not a changed-cache refusal.
    let frames = InboundFrameByteBudgets::new(2 * 1024 * 1024, 128 * 1024, 256 * 1024, 2).unwrap();
    let dispatch = InboundDispatchByteBudgets::new(2 * 1024 * 1024, 128 * 1024, 4096).unwrap();
    let mut maximum = [1024; CLASS_COUNT];
    maximum[Class::Safety.index()] = 100 * 1024;
    assert!(Pool::new(frames, dispatch, 3, maximum).is_err());
}

#[test]
fn protected_minimum_funds_two_mib_safety_without_raising_p() {
    let high = 128 * 1024 * 1024;
    let private = 17 * 1024 * 1024;
    let frames = InboundFrameByteBudgets::new(high, 64 * 1024 * 1024, private, 97).unwrap();
    let dispatch =
        InboundDispatchByteBudgets::new(high, 64 * 1024 * 1024, 2 * 1024 * 1024).unwrap();
    let maximum = [
        2 * 1024 * 1024,
        17 * 1024 * 1024,
        17 * 1024 * 1024,
        2 * 1024 * 1024,
        17 * 1024 * 1024,
        256 * 1024,
    ];
    let p = Pool::new(frames, dispatch, 8192, maximum).unwrap();
    let writer = writer_partitions(
        maximum,
        OutboundFrameQueueLimits::new_with_progress_reserve(
            high,
            64 * 1024 * 1024,
            private,
            8192,
            4096,
        ),
    )
    .unwrap();
    assert!(
        Class::HIGH
            .into_iter()
            .map(|class| writer[class.index()])
            .sum::<usize>()
            + CONTROL_BYTES
            <= high
    );
    assert!(
        Class::LOW
            .into_iter()
            .map(|class| writer[class.index()])
            .sum::<usize>()
            <= 64 * 1024 * 1024
    );
    assert_eq!(
        p.fallback[..Class::HIGH.len()].iter().sum::<usize>() + CONTROL_BYTES,
        private
    );
    assert!(
        p.private_maximum(Class::Safety).unwrap() >= maximum[Class::Safety.index()],
        "the Safety maximum is fully funded from the private corridor"
    );
}

#[test]
fn credit_pool_cannot_duplicate_partitions_while_guards_are_alive() {
    let p = pool(3);
    let same = Pool::new(p.frames.clone(), p.dispatch.clone(), 3, [1024; CLASS_COUNT]).unwrap();
    assert!(Arc::ptr_eq(&p, &same));
    assert!(Pool::new(p.frames.clone(), p.dispatch.clone(), 4, [1024; CLASS_COUNT]).is_err());
    let foreign = InboundDispatchByteBudgets::new(256 * 1024, 128 * 1024, 4096).unwrap();
    assert!(Pool::new(p.frames.clone(), foreign, 3, [1024; CLASS_COUNT]).is_err());
}

#[test]
fn issued_grant_already_owns_scratch_dispatch_and_exact_count() {
    let p = pool(3);
    let sender = peer(1);
    let mut ledger = Ledger::new(p.bind(sender.id()).unwrap());
    ledger.request(request([1; 32], Class::Payload, 1)).unwrap();
    let grant = ledger.next_grant().unwrap().unwrap();
    let charge = 200 + ENVELOPE_BYTES;
    assert_eq!(used(&p.frames.high), charge);
    assert_eq!(used(&p.frames.high_decode_scratch), charge);
    assert_eq!(used(&p.dispatch.high), charge);
    assert_eq!(
        used(&ledger.source.partition.counts[Class::Payload.index()]),
        1
    );
    assert!(ledger.next_grant().unwrap().is_none());
    let reservation = ledger.consume(&grant.with_kind(Kind::Data)).unwrap();
    assert!(ledger.consume(&grant.with_kind(Kind::Data)).is_err());
    drop(reservation);
    assert_eq!(used(&p.frames.high), 0);
    assert_eq!(used(&p.frames.high_decode_scratch), 0);
    assert_eq!(used(&p.dispatch.high), 0);
}

#[test]
fn window_grants_a_contiguous_prefix_and_spends_only_the_exact_head() {
    let p = pool_with_maximum(CREDIT_WINDOW * Class::ORDINARY_HIGH.len(), 8192);
    let mut ledger = Ledger::new(p.bind(peer(1).id()).unwrap());
    let class = Class::Payload;
    let i = class.index();
    let req = |n| request([5; 32], class, n);
    let data = |n| req(n).with_kind(Kind::Data);
    assert!(ledger.request(req(2)).is_err(), "gap before the head");
    for seq in 1..=CREDIT_WINDOW as u64 {
        ledger.request(req(seq)).unwrap();
        assert!(ledger.request(req(seq)).is_err(), "duplicate request");
        assert!(ledger.has_grant_candidate());
        assert!(ledger.consume(&data(seq)).is_err(), "no grant yet");
        assert_eq!(
            ledger.next_grant().unwrap(),
            Some(req(seq).with_kind(Kind::Grant))
        );
    }
    let tail = CREDIT_WINDOW as u64 + 1;
    assert!(!ledger.has_grant_candidate());
    assert!(ledger.next_grant().unwrap().is_none());
    assert!(
        ledger.request(req(tail)).is_err(),
        "unspent grants occupy the window"
    );
    assert!(
        ledger.consume(&data(2)).is_err(),
        "grants cannot be spent out of order"
    );
    assert!(ledger.consume(&req(1)).is_err(), "wrong record kind");
    assert_eq!(ledger.next[i], 1);
    assert_eq!(used(&ledger.source.partition.counts[i]), CREDIT_WINDOW);
    let charge = (200 + ENVELOPE_BYTES) * CREDIT_WINDOW;
    assert_eq!(used(&p.frames.high), charge);
    assert_eq!(used(&p.frames.high_decode_scratch), charge);
    assert_eq!(used(&p.dispatch.high), charge);

    let first = ledger.consume(&data(1)).unwrap();
    assert!(ledger.consume(&data(1)).is_err(), "no replay");
    ledger.request(req(tail)).unwrap();
    assert!(
        ledger.next_grant().unwrap().is_none(),
        "first still owns the count"
    );
    drop(first);
    assert_eq!(
        ledger.next_grant().unwrap(),
        Some(req(tail).with_kind(Kind::Grant))
    );
    for seq in 2..=tail {
        drop(ledger.consume(&data(seq)).unwrap());
    }
    assert_eq!(ledger.next[i], tail + 1);
    assert_eq!(used(&ledger.source.partition.counts[i]), 0);
    assert_eq!(used(&p.frames.high), 0);
    assert_eq!(used(&p.frames.high_decode_scratch), 0);
    assert_eq!(used(&p.dispatch.high), 0);
}

#[test]
fn low_lookahead_reserves_every_byte_and_never_spends_another_sources_share() {
    let share = 32 * 1024;
    let maximum = share / 2 - ENVELOPE_BYTES;
    let p = pool_with_sources(16, maximum, 2);
    let i = Class::Low.index();
    assert_eq!(p.grant_limits[i], share);
    for class in Class::ALL.into_iter().filter(|c| *c != Class::Low) {
        assert_eq!(p.grant_limits[class.index()], maximum + ENVELOPE_BYTES);
    }
    assert_ne!(p.geometry, pool_with_sources(16, maximum, 4).geometry);
    let mut ledgers = [1, 2].map(|source| Ledger::new(p.bind(peer(source).id()).unwrap()));
    let request = |seq, len| Header::request([9; 32], Class::Low, seq, len).unwrap();
    for ledger in &mut ledgers {
        assert!(ledger.request(request(1, maximum + 1)).is_err());
        for n in 1..=3 {
            ledger.request(request(n, maximum)).unwrap();
        }
        for n in 1..=2 {
            assert_eq!(
                ledger.next_grant().unwrap(),
                Some(request(n, maximum).with_kind(Kind::Grant))
            );
        }
        assert_eq!(ledger.unspent_bytes[i], share);
        assert!(!ledger.has_grant_candidate());
        assert!(ledger.next_grant().unwrap().is_none());
    }
    let budgets = [
        &p.class_bytes[i],
        &p.frames.low,
        &p.frames.low_decode_scratch,
        &p.dispatch.low,
    ];
    assert!(budgets.iter().all(|budget| used(budget) == 2 * share));
    // Consuming the header opens the byte window. No physical capacity is
    // returned until delivery and the final consumer releases its guard.
    let held = ledgers[0]
        .consume(&request(1, maximum).with_kind(Kind::Data))
        .unwrap();
    let message = held.delivered(peer(1), Fixture::Low(42), 33);
    assert!(ledgers[0].has_grant_candidate());
    assert!(ledgers[0].next_grant().unwrap().is_none());
    assert_eq!(used(&p.frames.low_decode_scratch), 2 * share - share / 2);
    assert_eq!(used(&p.frames.low), 2 * share);
    drop(message);
    assert_eq!(
        ledgers[0].next_grant().unwrap(),
        Some(request(3, maximum).with_kind(Kind::Grant))
    );
    drop(ledgers);
    assert!(budgets.iter().all(|budget| used(budget) == 0));
}

#[test]
fn blocked_request_keeps_smaller_successor_behind_it_and_other_classes_live() {
    // With 64 possible sources each share is smaller than one full frame.
    let p = pool_with_sources(6, 1024, 64);
    assert_eq!(p.grant_limits[Class::Low.index()], 1024 + ENVELOPE_BYTES);
    let mut ledger = Ledger::new(p.bind(peer(2).id()).unwrap());
    let first = Header::request([8; 32], Class::Low, 1, 1024).unwrap();
    let second = Header::request([8; 32], Class::Low, 2, 1).unwrap();
    ledger.request(first).unwrap();
    ledger.request(second).unwrap();
    let blocked = p
        .frames
        .low
        .try_reserve(p.frames.low.max_bytes - ENVELOPE_BYTES - 1, false)
        .unwrap();
    assert!(ledger.next_grant().unwrap().is_none());
    assert!(ledger.has_grant_candidate());
    assert_eq!(used(&ledger.source.partition.counts[Class::Low.index()]), 0);
    let safety = request([8; 32], Class::Safety, 1);
    ledger.request(safety).unwrap();
    assert_eq!(
        ledger.next_grant().unwrap(),
        Some(safety.with_kind(Kind::Grant))
    );
    drop(blocked);
    assert_eq!(
        ledger.next_grant().unwrap(),
        Some(first.with_kind(Kind::Grant))
    );
    assert!(
        !ledger.has_grant_candidate(),
        "maximum frame fills the byte window"
    );
    assert!(ledger.next_grant().unwrap().is_none());
    let held = ledger.consume(&first.with_kind(Kind::Data)).unwrap();
    assert!(ledger.has_grant_candidate());
    assert_eq!(
        ledger.next_grant().unwrap(),
        Some(second.with_kind(Kind::Grant))
    );
    assert_eq!(used(&p.frames.low), 1025 + 2 * ENVELOPE_BYTES);
    drop(ledger);
    assert_eq!(used(&p.frames.high), 0);
    assert_eq!(used(&p.frames.low), 1024 + ENVELOPE_BYTES);
    drop(held);
    assert_eq!(used(&p.frames.low), 0);
}

#[test]
fn credit_sequences_exhaust_without_wrapping_or_reserving_the_sentinel() {
    let p = pool(3);
    let mut ledger = Ledger::new(p.bind(peer(3).id()).unwrap());
    let i = Class::Control.index();
    ledger.next[i] = u64::MAX - 1;
    let req = |n| request([1; 32], Class::Control, n);
    ledger.request(req(u64::MAX - 1)).unwrap();
    assert!(ledger.request(req(u64::MAX)).is_err());
    let grant = ledger.next_grant().unwrap().unwrap();
    drop(ledger.consume(&grant.with_kind(Kind::Data)).unwrap());
    assert_eq!(ledger.next[i], u64::MAX);
    assert!(ledger.request(req(1)).is_err());
    assert!(ledger.request(req(u64::MAX)).is_err());
    assert!(!ledger.has_grant_candidate());
    assert_eq!(used(&ledger.source.partition.counts[i]), 0);
}

#[test]
fn continuously_ready_requests_retain_the_weighted_grant_order() {
    let p = pool(3);
    let mut ledger = Ledger::new(p.bind(peer(20).id()).unwrap());
    for class in Class::ALL {
        ledger.request(request([1; 32], class, 1)).unwrap();
    }
    for _ in 0..2 {
        for expected in Class::SCHEDULE {
            let grant = ledger.next_grant().unwrap().unwrap();
            assert_eq!(grant.class().unwrap(), expected);
            drop(ledger.consume(&grant.with_kind(Kind::Data)).unwrap());
            ledger
                .request(request([1; 32], expected, grant.sequence + 1))
                .unwrap();
        }
    }
}

#[test]
fn blocked_high_classes_yield_to_both_low_classes_and_resume_in_order() {
    use Class::{BlockSync, Low};

    let p = pool(3);
    let sender = peer(20);
    // The cursor may start before both high-class cycles, partway through
    // either one, or directly at the final low rank before wraparound.
    for (cursor, first, attempts) in [
        (0, BlockSync, [1, 1, 1, 1, 1, 0]),
        (2, BlockSync, [1, 1, 1, 1, 1, 0]),
        (5, BlockSync, [0, 1, 1, 1, 1, 0]),
        (7, BlockSync, [0, 0, 0, 1, 1, 0]),
        (9, Low, [0, 0, 0, 0, 0, 1]),
    ] {
        let mut ledger = Ledger::new(p.bind(sender.id()).unwrap());
        ledger.cursor = cursor;
        let mut held = Vec::new();
        for class in Class::HIGH {
            for _ in 0..p.counts[class.index()] {
                held.push(ledger.source.reserve(class, 200).unwrap());
            }
        }
        for class in Class::ALL {
            ledger.request(request([1; 32], class, 1)).unwrap();
        }

        let grant = ledger.next_grant().unwrap().unwrap();
        assert_eq!(grant.class().unwrap(), first, "cursor {cursor}");
        assert_eq!(ledger.reservation_attempts, attempts, "cursor {cursor}");
        let second = if first == Low { BlockSync } else { Low };
        assert_eq!(
            ledger.next_grant().unwrap().unwrap().class().unwrap(),
            second
        );
        assert!(ledger.next_grant().unwrap().is_none());

        drop(held);
        for expected in Class::HIGH {
            let grant = ledger.next_grant().unwrap().unwrap();
            assert_eq!(grant.class().unwrap(), expected, "cursor {cursor}");
        }
        assert!(!ledger.has_grant_candidate());
    }
}

#[test]
fn failed_multiresource_reservation_releases_every_partial_owner() {
    let p = pool(3);
    let sender = peer(2);
    let source = p.bind(sender.id()).unwrap();
    let scratch = p
        .frames
        .high_decode_scratch
        .try_reserve(p.frames.high_decode_scratch.max_bytes, false)
        .unwrap();
    let private = source.partition.fallback[Class::Payload.index()]
        .try_reserve(p.fallback[Class::Payload.index()], false)
        .unwrap();
    assert!(source.reserve(Class::Payload, 200).is_none());
    assert_eq!(used(&p.frames.high), 0);
    assert_eq!(used(&source.partition.counts[Class::Payload.index()]), 0);
    assert_eq!(used(&p.class_bytes[Class::Payload.index()]), 0);
    drop((scratch, private));
    assert!(source.reserve(Class::Payload, 200).is_some());
}

#[test]
fn private_grant_survives_another_peers_same_class_and_global_scratch_reservations() {
    let maximum = 1024;
    let high = Class::HIGH.len() * (maximum + ENVELOPE_BYTES);
    let frames = InboundFrameByteBudgets::new(high, 8192, 256 * 1024, 2).unwrap();
    assert!(frames.install_protected_sources(HashSet::new()));
    let p = Pool::new(
        frames,
        InboundDispatchByteBudgets::new(high, 8192, 0).unwrap(),
        3,
        [maximum; CLASS_COUNT],
    )
    .unwrap();
    let a = peer(21);
    let b = peer(22);
    let mut first = Ledger::new(p.bind(a.id()).unwrap());
    for class in Class::HIGH {
        first
            .request(Header::request([21; 32], class, 1, maximum).unwrap())
            .unwrap();
        first
            .next_grant()
            .unwrap()
            .expect("A's exact unspent grant");
    }
    // Four genuinely issued, still-unspent grants occupy the complete primary
    // source/scratch/dispatch pools, including the same Safety class.
    assert_eq!(used(&p.frames.high), high);
    assert_eq!(used(&p.frames.high_decode_scratch), high);
    assert_eq!(used(&p.dispatch.high), high);
    let mut second = Ledger::new(p.bind(b.id()).unwrap());
    let before = used(&second.source.reserve);
    second
        .request(Header::request([22; 32], Class::Safety, 1, maximum).unwrap())
        .unwrap();
    let grant = second
        .next_grant()
        .unwrap()
        .expect("B has its own fully funded fallback");
    let reservation = second.consume(&grant.with_kind(Kind::Data)).unwrap();
    assert!(reservation.retention.class_bytes.is_none());
    assert_eq!(
        used(&second.source.reserve) - before,
        3 * (maximum + ENVELOPE_BYTES)
    );
    assert_eq!(used(&p.frames.high_decode_scratch), high);
    drop(reservation);
    assert_eq!(used(&second.source.reserve), before);
    drop((first, second));
    assert_eq!(used(&p.frames.high), 0);
    assert_eq!(used(&p.frames.high_decode_scratch), 0);
    assert_eq!(used(&p.dispatch.high), 0);
}

#[test]
fn replacement_control_owner_requires_old_reader_close_but_not_delivered_drain() {
    let p = pool(3);
    let sender = peer(23);
    let source = p.bind(sender.id()).unwrap();
    assert!(p.bind(sender.id()).is_err());
    let delivered = source.reserve(Class::Payload, 200).unwrap().delivered(
        sender.clone(),
        Fixture::Payload(1),
        77,
    );
    drop(source);
    let successor = p.bind(sender.id()).unwrap();
    assert!(successor.reserve(Class::Payload, 200).is_none());
    drop(delivered);
    assert!(successor.reserve(Class::Payload, 200).is_some());
}

#[test]
fn ordinary_count_saturation_does_not_consume_other_class_or_safety_grants() {
    let p = pool(3);
    let sender = peer(3);
    let source = p.bind(sender.id()).unwrap();
    let bulk = source.reserve(Class::Payload, 200).unwrap();
    assert!(source.reserve(Class::Payload, 200).is_none());
    let lane = source.reserve(Class::Lane, 200).unwrap();
    let control = source.reserve(Class::Control, 200).unwrap();
    let safety = source.reserve(Class::Safety, 200).unwrap();
    let low = source.reserve(Class::Low, 200).unwrap();
    drop((lane, control, safety, low));
    assert!(source.reserve(Class::Payload, 200).is_none());
    drop(bulk);
    assert!(source.reserve(Class::Payload, 200).is_some());
}

#[test]
fn grant_deliveries_share_the_bound_hop_across_relay_mapping_and_teardown() {
    let p = pool(8);
    let sender = peer(4);
    let source = p.bind(sender.id()).unwrap();
    let first =
        source
            .reserve(Class::Low, 200)
            .unwrap()
            .delivered(sender.clone(), Fixture::Low(1), 33);
    let [second, ..] = source.run_successors(200).unwrap();
    let second = second.delivered(sender.clone(), Fixture::Low(2), 33);
    assert!(std::ptr::eq(
        first.authenticated_via(),
        source.peer.as_ref()
    ));
    assert!(std::ptr::eq(
        first.authenticated_via(),
        second.authenticated_via()
    ));

    let origin = peer(5);
    let mapped = first.map_payload(|_, value| (origin.clone(), value));
    drop(source);
    assert_eq!(mapped.peer.id(), origin.id());
    let (_, via, _, _, guard) = mapped.into_parts();
    assert_eq!(&via, sender.id());
    assert!(std::ptr::eq(
        guard.authenticated_via(),
        second.authenticated_via()
    ));
    drop(second);
    assert_eq!(guard.authenticated_via(), sender.id());
}

#[test]
fn dropping_tenure_reclaims_only_unspent_grants_not_delivered_owners() {
    let p = pool(3);
    let sender = peer(4);
    let source = p.bind(sender.id()).unwrap();
    let partition = Arc::downgrade(&source.partition);
    let mut ledger = Ledger::new(source);
    ledger.request(request([4; 32], Class::Payload, 1)).unwrap();
    ledger.request(request([4; 32], Class::Control, 1)).unwrap();
    let first = ledger.next_grant().unwrap().unwrap();
    assert_eq!(first.class().unwrap(), Class::Payload);
    ledger.next_grant().unwrap().unwrap(); // retained, never consumed
    let held = ledger
        .consume(&first.with_kind(Kind::Data))
        .unwrap()
        .delivered(sender.clone(), Fixture::Payload(3), 12);
    assert_eq!(used(&p.frames.high_decode_scratch), 200 + ENVELOPE_BYTES);
    drop(ledger);
    assert_eq!(used(&p.frames.high_decode_scratch), 0);
    // The delivered count guard retains the registry owner and therefore
    // exactly one strong reference to the installed partition.
    assert_eq!(partition.strong_count(), 1);
    let replacement = p.bind(sender.id()).unwrap();
    assert!(Arc::ptr_eq(
        &replacement.partition,
        &partition.upgrade().unwrap()
    ));
    assert!(replacement.reserve(Class::Payload, 200).is_none());
    assert!(replacement.reserve(Class::Control, 200).is_some());
    assert!(held.try_clone_retained().is_none());
    let (_, _, _, _, guard) = held.into_parts();
    assert!(replacement.reserve(Class::Payload, 200).is_none());
    drop(guard);
    assert!(replacement.reserve(Class::Payload, 200).is_some());
    drop(replacement);
    assert!(partition.upgrade().is_none());
}

#[test]
fn canonical_record_rejects_substitution_replay_and_extra_inner_frame() {
    let cipher = crypto();
    let header = Header::request([8; 32], Class::Control, 1, 3)
        .unwrap()
        .with_kind(Kind::Data);
    let (encoded, mut encrypted) = record::seal(&cipher, &header, b"abc").unwrap();
    assert_eq!(Header::decode(&encoded).unwrap(), header);
    let altered = Header::request([8; 32], Class::Payload, 1, 3)
        .unwrap()
        .with_kind(Kind::Data)
        .bytes()
        .unwrap();
    assert!(record::open(&cipher, &altered, &mut encrypted.clone()).is_err());
    assert_eq!(
        record::open(&cipher, &encoded, &mut encrypted).unwrap(),
        b"abc"
    );
    let mut trailing = encoded.clone();
    trailing.push(0);
    assert!(Header::decode(&trailing).is_err());
    assert!(Header::decode(&vec![0; record::HEADER_CAP + 1]).is_err());
    let p = pool(3);
    let sender = peer(5);
    let mut ledger = Ledger::new(p.bind(sender.id()).unwrap());
    let original = request([8; 32], Class::Control, 1);
    ledger.request(original).unwrap();
    assert!(ledger.request(original).is_err());
    let grant = ledger.next_grant().unwrap().unwrap();
    assert!(
        ledger
            .consume(&request([9; 32], Class::Control, 1).with_kind(Kind::Data))
            .is_err()
    );
    assert!(
        ledger
            .consume(&request([8; 32], Class::Control, 2).with_kind(Kind::Data))
            .is_err()
    );
    drop(ledger.consume(&grant.with_kind(Kind::Data)).unwrap());
    assert!(ledger.request(original).is_err());
    let value = Fixture::Control(7);
    let mut wire = Vec::new();
    run::receive_credit_encode(&value, &mut wire).unwrap();
    let caps = crate::network::TopicFrameCaps::uniform(1024);
    assert!(run::receive_credit_decode::<Fixture>(&wire, Class::Control, caps, None).is_ok());
    assert!(run::receive_credit_decode::<Fixture>(&wire, Class::Payload, caps, None).is_err());
    let original = wire.clone();
    wire.extend_from_slice(&original);
    assert!(run::receive_credit_decode::<Fixture>(&wire, Class::Control, caps, None).is_err());
}

#[test]
fn full_session_binding_is_directional_and_rejects_foreign_transport_or_geometry() {
    let local = peer(6);
    let remote = peer(7);
    let network = test_network_id("credit binding");
    let left = record::Binding::verified(
        &network,
        local.id(),
        remote.id(),
        [3; 32],
        [4; 32],
        [5; 32],
        [6; 32],
    )
    .unwrap();
    let right = record::Binding::verified(
        &network,
        remote.id(),
        local.id(),
        [3; 32],
        [4; 32],
        [6; 32],
        [5; 32],
    )
    .unwrap();
    assert_eq!(left.outgoing, right.incoming);
    assert_ne!(left.outgoing, left.incoming);
    let changed = record::Binding::verified(
        &network,
        local.id(),
        remote.id(),
        [3; 32],
        [9; 32],
        [5; 32],
        [6; 32],
    )
    .unwrap();
    let header = request(left.outgoing, Class::Lane, 1);
    assert!(header.check(&changed.outgoing).is_err());
    let changed = record::Binding::verified(
        &network,
        local.id(),
        remote.id(),
        [3; 32],
        [4; 32],
        [5; 32],
        [7; 32],
    )
    .unwrap();
    assert!(header.check(&changed.outgoing).is_err());
    assert!(
        record::Binding::verified(
            &network,
            local.id(),
            local.id(),
            [3; 32],
            [4; 32],
            [5; 32],
            [6; 32]
        )
        .is_err()
    );
}

pub(super) fn post(value: Fixture) -> (RetainedPost<Fixture>, oneshot::Receiver<()>) {
    let budget = SharedByteBudget::new(4096, 0).unwrap();
    let (sender, receiver) = oneshot::channel();
    (
        RetainedPost::new(
            value,
            OutboundPostOwnership::new(budget.try_reserve(2048, false).unwrap(), Some(sender)),
        ),
        receiver,
    )
}
fn enqueue(stream: &mut CreditStream<Cipher, Fixture>, value: Fixture) -> oneshot::Receiver<()> {
    let (post, receiver) = post(value);
    assert!(stream.enqueue(post).is_ok());
    receiver
}

fn partial_pair() -> (
    CreditStream<Cipher, Fixture>,
    CreditStream<Cipher, Fixture>,
    Arc<Pool>,
) {
    let a = peer(10);
    let b = peer(11);
    let pa = pool(3);
    let pb = pool(3);
    let cipher = crypto();
    let network = test_network_id("partial duplex credits");
    let ba = record::Binding::verified(
        &network,
        a.id(),
        b.id(),
        cipher.session_binding,
        [12; 32],
        pa.geometry,
        pb.geometry,
    )
    .unwrap();
    let bb = record::Binding::verified(
        &network,
        b.id(),
        a.id(),
        cipher.session_binding,
        [12; 32],
        pb.geometry,
        pa.geometry,
    )
    .unwrap();
    let (io_a, io_b) = tokio::io::duplex(7); // force prefix/header/payload partial writes
    let (ra, wa) = tokio::io::split(io_a);
    let (rb, wb) = tokio::io::split(io_b);
    let limits = OutboundFrameQueueLimits::new_with_progress_reserve(
        256 * 1024,
        128 * 1024,
        256 * 1024,
        32,
        32,
    );
    let caps = crate::network::TopicFrameCaps::uniform(1024);
    let sa = CreditStream::<Cipher, Fixture>::new(
        negotiation::OwnedTransport {
            read: Box::new(ra),
            write: Box::new(wa),
            source: pa.bind(b.id()).unwrap(),
        },
        ba,
        cipher.clone(),
        b,
        100,
        stream::CreditStreamConfig {
            caps,
            maximum: [1024; CLASS_COUNT],
            limits,
            idle_timeout: Duration::from_secs(20),
        },
    )
    .unwrap();
    let sb = CreditStream::<Cipher, Fixture>::new(
        negotiation::OwnedTransport {
            read: Box::new(rb),
            write: Box::new(wb),
            source: pb.bind(a.id()).unwrap(),
        },
        bb,
        cipher,
        a,
        101,
        stream::CreditStreamConfig {
            caps,
            maximum: [1024; CLASS_COUNT],
            limits,
            idle_timeout: Duration::from_secs(20),
        },
    )
    .unwrap();
    (sa, sb, pb)
}

#[tokio::test(start_paused = true)]
async fn sliding_window_turns_over_with_one_receive_slot_and_seven_byte_io() {
    let (mut sender, mut receiver, pool) = partial_pair();
    let total = 2 * CREDIT_WINDOW + 3;
    let mut posted = 0;
    let mut received = 0;
    let mut acks = VecDeque::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while received < total || !acks.is_empty() {
            while posted < total && sender.can_enqueue(Class::Payload) {
                let value = Fixture::Payload(u8::try_from(posted).unwrap());
                acks.push_back(enqueue(&mut sender, value));
                posted += 1;
            }
            assert!(acks.len() <= CREDIT_WINDOW);
            tokio::select! {
                sent = sender.step() => assert!(sent.unwrap().is_none()),
                delivered = receiver.step() => {
                    if let Some(msg) = delivered.unwrap() {
                        assert!(matches!(msg.payload, Fixture::Payload(n) if usize::from(n) == received));
                        received += 1;
                    }
                }
            }
            while let Some(ack) = acks.front_mut() {
                match ack.try_recv() {
                    Ok(()) => { acks.pop_front(); }
                    Err(oneshot::error::TryRecvError::Empty) => break,
                    Err(oneshot::error::TryRecvError::Closed) => panic!("unflushed post lost"),
                }
            }
        }
    })
    .await
    .expect("all windows drain in order");
    assert_eq!(posted, total);
    assert_eq!(used(&pool.frames.high), 0);
    assert_eq!(used(&pool.dispatch.high), 0);
}

#[tokio::test(start_paused = true)]
async fn real_partial_duplex_grants_other_classes_past_blocked_body_then_services_body() {
    let (mut sa, mut sb, pb) = partial_pair();
    let mut first_ack = enqueue(&mut sa, Fixture::Payload(1));
    let first = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            tokio::select! {
                a = sa.step() => { assert!(a.unwrap().is_none()); },
                b = sb.step() => { if let Some(value) = b.unwrap() { break value; } }
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(first.payload.admission_class(), Class::Payload);
    // Flush ownership may complete after the receiver sees the final bytes.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match first_ack.try_recv() {
                Ok(()) => break,
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    panic!("post owner closed without flush")
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
            }
            tokio::select! { a = sa.step() => { a.unwrap(); }, b = sb.step() => { b.unwrap(); } }
        }
    })
    .await
    .unwrap();
    let _bulk_ack = enqueue(&mut sa, Fixture::Payload(2));
    let _lane_ack = enqueue(&mut sa, Fixture::Lane(3));
    let _control_ack = enqueue(&mut sa, Fixture::Control(4));
    let _safety_ack = enqueue(&mut sa, Fixture::Safety(5));
    let _block_sync_ack = enqueue(&mut sa, Fixture::BlockSync(6));
    let mut received = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while received.len() < 4 {
            tokio::select! {
                a = sa.step() => { a.unwrap(); },
                b = sb.step() => { if let Some(value) = b.unwrap() { received.push(value); } }
            }
        }
    })
    .await
    .unwrap();
    assert!(
        received
            .iter()
            .any(|p| p.payload.admission_class() == Class::Lane)
    );
    assert!(
        received
            .iter()
            .any(|p| p.payload.admission_class() == Class::Control)
    );
    assert!(
        received
            .iter()
            .all(|p| p.payload.admission_class() != Class::Payload)
    );
    assert!(
        received
            .iter()
            .any(|p| p.payload.admission_class() == Class::Safety)
    );
    assert!(
        received
            .iter()
            .any(|p| p.payload.admission_class() == Class::BlockSync)
    );
    assert!(
        used(&pb.frames.low) > 0,
        "BlockSync remains charged to low bytes"
    );
    // Probes use fixed authenticated transport cells while application Bulk
    // remains blocked. Neither local writes nor partial reads count as liveness.
    // Both production endpoints probe every idle_timeout / 2. Repeating past
    // the initial burst must not charge solicited Pongs to remote Ping credit.
    for _ in 0..4 {
        tokio::time::advance(Duration::from_secs(10)).await;
        sa.request_ping().unwrap();
        sb.request_ping().unwrap();
        let before_a = sa.authenticated_records();
        let before_b = sb.authenticated_records();
        tokio::time::timeout(Duration::from_secs(5), async {
            while sa.probe_pending() || sb.probe_pending() {
                tokio::select! {
                    a = sa.step() => { assert!(a.unwrap().is_none()); },
                    b = sb.step() => { assert!(b.unwrap().is_none()); }
                }
            }
        })
        .await
        .unwrap();
        assert!(sa.authenticated_records() >= before_a + 2);
        assert!(sb.authenticated_records() >= before_b + 2);
    }
    assert_eq!(
        used(&pb.frames.high_decode_scratch),
        0,
        "no scratch granted to blocked second Bulk"
    );
    drop(first); // real retained source/count/dispatch ownership, not a fake flag
    let next = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            tokio::select! {
                a = sa.step() => { a.unwrap(); },
                b = sb.step() => { if let Some(value) = b.unwrap() { break value; } }
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(next.payload.admission_class(), Class::Payload);
    assert!(used(&pb.frames.high) <= pb.frames.high.max_bytes);
    assert!(used(&pb.dispatch.high) <= pb.dispatch.high.max_bytes);
    drop((received, next, sa, sb));
    assert_eq!(used(&pb.frames.high), 0);
    assert_eq!(used(&pb.dispatch.high), 0);
}

#[test]
fn mandatory_writer_geometry_rejects_unfunded_bytes_counts_and_overflow() {
    let limits = OutboundFrameQueueLimits::new_with_progress_reserve(
        256 * 1024,
        128 * 1024,
        256 * 1024,
        32,
        32,
    );
    let bytes = writer_partitions([1024; CLASS_COUNT], limits).unwrap();
    assert_eq!(bytes, [2 * 1024 + ENVELOPE_BYTES; CLASS_COUNT]);
    let mut bad = limits;
    bad.high_max_bytes = CONTROL_BYTES;
    assert!(writer_partitions([1024; CLASS_COUNT], bad).is_err());
    let mut bad = limits;
    bad.low_max_bytes = bytes[Class::BlockSync.index()] - 1;
    assert!(writer_partitions([1024; CLASS_COUNT], bad).is_err());
    let mut bad = limits;
    bad.high_max_frames = Class::HIGH.len() - 1;
    assert!(writer_partitions([1024; CLASS_COUNT], bad).is_err());
    let mut bad = limits;
    bad.low_max_frames = Class::LOW.len() - 1;
    assert!(writer_partitions([1024; CLASS_COUNT], bad).is_err());
    assert!(writer_partitions([usize::MAX; CLASS_COUNT], limits).is_err());
    assert!(writer_partitions([0; CLASS_COUNT], limits).is_err());
}

#[tokio::test(flavor = "current_thread")]
async fn grant_release_wakes_streams_only_while_one_waits_for_capacity() {
    use std::future::Future as _;
    use std::task::{Context, Poll};
    let p = pool(3);
    let source = p.bind(peer(91).id()).unwrap();
    let poll_once = |notified: &mut std::pin::Pin<&mut tokio::sync::futures::Notified<'_>>| {
        let mut context = Context::from_waker(std::task::Waker::noop());
        notified.as_mut().poll(&mut context)
    };
    // Nobody waits: a release must not wake the registered notification.
    let idle = p.changed.notified();
    tokio::pin!(idle);
    idle.as_mut().enable();
    drop(source.reserve(Class::Lane, 200).expect("free capacity"));
    assert_eq!(p.blocked.load(Ordering::SeqCst), 0);
    assert!(
        matches!(poll_once(&mut idle), Poll::Pending),
        "an idle pool release must not wake every peer task"
    );
    // A release between the reservation attempt and the first poll must
    // still wake the registered stream, without eagerly enabling its waker.
    let registration = BlockedOnRelease::register(&p);
    let waiting = p.changed.notified();
    tokio::pin!(waiting);
    drop(source.reserve(Class::Lane, 200).expect("free capacity"));
    assert!(
        matches!(poll_once(&mut waiting), Poll::Ready(())),
        "released capacity must wake a stream waiting for a grant"
    );
    drop(registration);
    assert_eq!(p.blocked.load(Ordering::SeqCst), 0);
}

#[test]
fn sealed_record_is_one_buffer_with_the_canonical_wire_layout() {
    let cipher = crypto();
    let header = Header::request([7; 32], Class::Lane, 1, 3)
        .unwrap()
        .with_kind(Kind::Data);
    let record = record::seal_record(&cipher, &header, b"abc").unwrap();
    let header_bytes = header.bytes().unwrap();
    assert_eq!(
        record[..4],
        u32::try_from(header_bytes.len()).unwrap().to_be_bytes()
    );
    assert_eq!(&record[4..4 + header_bytes.len()], header_bytes.as_slice());
    let mut sealed = record[4 + header_bytes.len()..].to_vec();
    assert_eq!(
        sealed.len(),
        record::encrypted_len::<Cipher>(3).unwrap(),
        "nothing but the sealed body follows the header"
    );
    assert_eq!(
        record::open(&cipher, &header_bytes, &mut sealed).unwrap(),
        b"abc"
    );
    let mut tampered = record[4 + header_bytes.len()..].to_vec();
    let altered = header.with_kind(Kind::Grant).bytes().unwrap();
    assert!(
        record::open(&cipher, &altered, &mut tampered).is_err(),
        "the header remains authenticated as AAD"
    );
    assert!(
        record::seal_record(&cipher, &header.with_kind(Kind::Request), b"x").is_err(),
        "control records carry only an authenticated empty body"
    );
    assert!(record::seal_record(&cipher, &header, b"ab").is_err());
}

#[test]
fn data_encoding_and_sealing_share_the_reserved_wire_buffer() {
    let cipher = crypto();
    for length in [1, 256 * 1024] {
        let payload = vec![0x5a_u8; length];
        let canonical = norito::encode_canonical(&payload).unwrap();
        let header = Header::request([8; 32], Class::Payload, 1, canonical.len())
            .unwrap()
            .with_kind(Kind::Data);
        let encoded = header.bytes().unwrap();
        let body_start = 4 + encoded.len();
        let total = body_start + record::encrypted_len::<Cipher>(canonical.len()).unwrap();
        let prepared = record::PreparedRecord::new::<Cipher>(
            header,
            &Header::layout().unwrap(),
            canonical.len(),
            Vec::new(),
            None,
            |out, prefix| {
                assert!(out.capacity() >= total);
                // Body selection precedes final header encoding.
                assert!(prefix.iter().all(|byte| *byte == 0));
                let allocation = out.as_ptr();
                run::receive_credit_encode_with_prefix(&payload, out, prefix)?;
                assert_eq!(out.as_ptr(), allocation);
                assert_eq!(&out[prefix.len()..], canonical.as_slice());
                Ok(())
            },
        )
        .unwrap();
        let allocation = prepared.bytes().as_ptr();
        let mut wire = prepared.seal(&cipher).unwrap();
        assert_eq!(wire.as_ptr(), allocation);
        assert_eq!(wire.len(), total);
        assert_eq!(&wire[4..body_start], encoded.as_slice());
        assert_eq!(
            record::open(&cipher, &encoded, &mut wire[body_start..]).unwrap(),
            canonical.as_slice()
        );
    }
}

#[test]
fn prepared_record_rejects_short_and_long_payloads_after_encoding() {
    let header = Header::request([9; 32], Class::Payload, 1, 3)
        .unwrap()
        .with_kind(Kind::Data);
    for actual in [2, 4] {
        let result = record::PreparedRecord::new::<Cipher>(
            header,
            &Header::layout().unwrap(),
            3,
            Vec::new(),
            None,
            |out, prefix| {
                out.extend_from_slice(prefix);
                out.resize(prefix.len() + actual, 0);
                Ok(())
            },
        );
        assert!(matches!(result, Err(Error::Format)));
    }
}

#[test]
fn reader_places_every_sealed_body_for_aligned_in_place_decoding() {
    let buffer = vec![0_u8; 512];
    for align in [1_usize, 2, 4, 8, 16, 32, 64] {
        for nonce in [0_usize, 12, 24] {
            for skew in 0..8 {
                let slice = &buffer[skew..];
                let start = stream::aligned_body_start(slice, nonce, align);
                assert!(start < align);
                assert_eq!(
                    (slice.as_ptr() as usize + start + nonce) % align,
                    0,
                    "the decrypted payload starts at an aligned address"
                );
            }
        }
    }
}

fn low_request(sequence: u64, length: usize) -> Header {
    Header::request([7; 32], Class::Low, sequence, length).unwrap()
}

#[test]
fn paired_grant_funds_both_records_before_either_header_and_spends_in_order() {
    let p = pool_with_maximum(4, 8192);
    let mut ledger = Ledger::new(p.bind(peer(1).id()).unwrap());
    let i = Class::Low.index();
    let req = low_request(1, 4096).with_kind(Kind::RequestRun);
    let data = |seq| low_request(seq, 4096).with_kind(Kind::Data);
    ledger.request(req).unwrap();
    assert_eq!(
        ledger.next_grant().unwrap(),
        Some(req.with_kind(Kind::GrantPair))
    );
    assert!(!ledger.has_grant_candidate());
    assert!(ledger.request(req).is_err());
    assert!(ledger.consume(&data(2)).is_err());
    let charge = 4096 + ENVELOPE_BYTES;
    let budgets = [
        &p.class_bytes[i],
        &p.frames.low,
        &p.frames.low_decode_scratch,
        &p.dispatch.low,
    ];
    assert_eq!(ledger.unspent_bytes[i], 2 * charge);
    assert_eq!(used(&ledger.source.partition.counts[i]), 2);
    assert!(budgets.iter().all(|budget| used(budget) == 2 * charge));

    let first = ledger.consume(&data(1)).unwrap();
    assert_eq!(ledger.unspent_bytes[i], charge);
    assert!(ledger.consume(&data(1)).is_err());
    assert!(
        ledger
            .consume(&low_request(2, 4095).with_kind(Kind::Data))
            .is_err()
    );
    let second = ledger.consume(&data(2)).unwrap();
    assert_eq!(first.scope, GrantScope::Run);
    assert_eq!(second.scope, GrantScope::Run);
    assert_eq!(ledger.unspent_bytes[i], 0);
    assert!(ledger.consume(&data(2)).is_err());
    assert!(
        ledger
            .return_advance(data(2).with_kind(Kind::Return))
            .is_err()
    );
    assert!(budgets.iter().all(|budget| used(budget) == 2 * charge));
    drop((first, second));
    assert_eq!(used(&ledger.source.partition.counts[i]), 0);
    assert!(budgets.iter().all(|budget| used(budget) == 0));
}

#[test]
fn closing_a_pair_releases_only_the_unspent_grant_across_reconnect() {
    let p = pool(4);
    let sender = peer(1);
    let mut ledger = Ledger::new(p.bind(sender.id()).unwrap());
    let req = low_request(1, 200).with_kind(Kind::RequestRun);
    ledger.request(req).unwrap();
    assert_eq!(
        ledger.next_grant().unwrap(),
        Some(req.with_kind(Kind::GrantPair))
    );
    let delivery = ledger
        .consume(&req.with_kind(Kind::Data))
        .unwrap()
        .delivered(sender.clone(), Fixture::Low(1), 33);
    let charge = 200 + ENVELOPE_BYTES;
    assert_eq!(used(&p.frames.low), 2 * charge);
    assert_eq!(used(&p.frames.low_decode_scratch), charge);
    drop(ledger);
    let replacement = p.bind(sender.id()).unwrap();
    assert_eq!(used(&p.frames.low), charge);
    assert_eq!(used(&p.dispatch.low), charge);
    assert_eq!(used(&p.frames.low_decode_scratch), 0);
    let counts = &replacement.partition.counts[Class::Low.index()];
    assert_eq!(used(counts), 1);
    drop(delivery);
    assert_eq!(used(counts), 0);
    assert_eq!(used(&p.frames.low), 0);
    assert_eq!(used(&p.dispatch.low), 0);
}

#[test]
fn only_an_exact_unused_advance_can_be_returned_once() {
    let p = pool_with_maximum(4, 8192);
    let mut ledger = Ledger::new(p.bind(peer(1).id()).unwrap());
    let req = low_request(1, 4096).with_kind(Kind::RequestRun);
    ledger.request(req).unwrap();
    assert_eq!(
        ledger.next_grant().unwrap(),
        Some(req.with_kind(Kind::GrantPair))
    );
    let held = ledger.consume(&req.with_kind(Kind::Data)).unwrap();
    let next = low_request(2, 4096);
    for invalid in [
        low_request(1, 4096),
        low_request(3, 4096),
        low_request(2, 4095),
        Header::request([8; 32], Class::Low, 2, 4096).unwrap(),
        Header::request([7; 32], Class::Safety, 2, 4096).unwrap(),
    ] {
        assert!(
            ledger
                .return_advance(invalid.with_kind(Kind::Return))
                .is_err()
        );
    }
    assert!(ledger.return_advance(next).is_err());
    assert_eq!(used(&p.frames.low), 2 * (4096 + ENVELOPE_BYTES));
    ledger.return_advance(next.with_kind(Kind::Return)).unwrap();
    assert_eq!(used(&p.frames.low), 4096 + ENVELOPE_BYTES);
    assert!(ledger.return_advance(next.with_kind(Kind::Return)).is_err());
    assert!(ledger.consume(&next.with_kind(Kind::Data)).is_err());
    ledger.request(next).unwrap();
    assert_eq!(
        ledger.next_grant().unwrap(),
        Some(next.with_kind(Kind::Grant))
    );
    assert!(ledger.return_advance(next.with_kind(Kind::Return)).is_err());
    drop(ledger);
    assert_eq!(used(&p.frames.low), 4096 + ENVELOPE_BYTES);
    drop(held);
    assert_eq!(used(&p.frames.low), 0);
}

#[test]
fn crossing_request_replaces_only_the_advance_even_before_first_data() {
    for length in [4096, 7000] {
        let p = pool_with_maximum(4, 8192);
        let mut ledger = Ledger::new(p.bind(peer(1).id()).unwrap());
        let first = low_request(1, 4096).with_kind(Kind::RequestRun);
        ledger.request(first).unwrap();
        assert_eq!(
            ledger.next_grant().unwrap(),
            Some(first.with_kind(Kind::GrantPair))
        );
        let next = low_request(2, length);
        ledger.request(next).unwrap();
        assert_eq!(used(&p.frames.low), 4096 + ENVELOPE_BYTES);
        assert!(ledger.request(next).is_err());
        drop(ledger.consume(&first.with_kind(Kind::Data)).unwrap());
        assert!(ledger.consume(&next.with_kind(Kind::Data)).is_err());
        assert_eq!(
            ledger.next_grant().unwrap(),
            Some(next.with_kind(Kind::Grant))
        );
        drop(ledger.consume(&next.with_kind(Kind::Data)).unwrap());
        assert_eq!(used(&p.frames.low), 0);
    }
}

#[test]
fn requesting_a_later_sequence_commits_the_advance_to_fifo_delivery() {
    let p = pool_with_maximum(6, 8192);
    let mut ledger = Ledger::new(p.bind(peer(1).id()).unwrap());
    let first = low_request(1, 4096).with_kind(Kind::RequestRun);
    let second = low_request(2, 4096);
    let third = low_request(3, 2048);
    ledger.request(first).unwrap();
    assert_eq!(
        ledger.next_grant().unwrap(),
        Some(first.with_kind(Kind::GrantPair))
    );
    ledger.request(third).unwrap();
    assert!(
        ledger
            .return_advance(second.with_kind(Kind::Return))
            .is_err()
    );
    assert!(ledger.request(second).is_err());
    assert_eq!(
        ledger.next_grant().unwrap(),
        Some(third.with_kind(Kind::Grant))
    );
    drop(ledger.consume(&first.with_kind(Kind::Data)).unwrap());
    assert!(ledger.consume(&third.with_kind(Kind::Data)).is_err());
    drop(ledger.consume(&second.with_kind(Kind::Data)).unwrap());
    drop(ledger.consume(&third.with_kind(Kind::Data)).unwrap());
    assert_eq!(used(&p.frames.low), 0);
}

#[test]
fn advance_headroom_preserves_one_maximum_low_frame_across_all_sources() {
    let maximum = 32 * 1024 - ENVELOPE_BYTES;
    let p = pool_with_sources(16, maximum, 4);
    let i = Class::Low.index();
    let cap = p.class_bytes[i].max_bytes;
    let share = (cap - maximum - ENVELOPE_BYTES) / 4;
    let length = share - ENVELOPE_BYTES;
    let mut ledgers = [1, 2, 3, 4].map(|n| Ledger::new(p.bind(peer(n).id()).unwrap()));
    for ledger in &mut ledgers {
        let first = low_request(1, length + 1).with_kind(Kind::RequestRun);
        ledger.request(first).unwrap();
        assert_eq!(
            ledger.next_grant().unwrap(),
            Some(first.with_kind(Kind::Grant))
        );
        drop(ledger.consume(&first.with_kind(Kind::Data)).unwrap());

        let next = low_request(2, length).with_kind(Kind::RequestRun);
        ledger.request(next).unwrap();
        assert_eq!(
            ledger.next_grant().unwrap(),
            Some(next.with_kind(Kind::GrantPair))
        );
        drop(ledger.consume(&next.with_kind(Kind::Data)).unwrap());
    }
    assert_eq!(used(&p.class_bytes[i]), share * 4);
    let held = ledgers[0].source.reserve(Class::Low, maximum).unwrap();
    assert_eq!(used(&p.class_bytes[i]), cap);
    drop(ledgers);
    assert_eq!(used(&p.class_bytes[i]), maximum + ENVELOPE_BYTES);
    drop(held);
    assert_eq!(used(&p.class_bytes[i]), 0);
}

#[test]
fn unavailable_advance_count_or_dispatch_downgrades_without_reserving_a_successor() {
    for count in [3, 8] {
        let p = pool_with_maximum(count, 8192);
        let mut ledger = Ledger::new(p.bind(peer(1).id()).unwrap());
        let i = Class::Low.index();
        let charge = 4096 + ENVELOPE_BYTES;
        // Either one Low count slot or only one record's dispatch bytes remain.
        let blocked = (count == 8).then(|| {
            p.dispatch
                .low
                .try_reserve(p.dispatch.low.max_bytes - charge, false)
                .unwrap()
        });
        let first = low_request(1, 4096).with_kind(Kind::RequestRun);
        ledger.request(first).unwrap();
        assert_eq!(
            ledger.next_grant().unwrap(),
            Some(first.with_kind(Kind::Grant))
        );
        drop(blocked);
        assert_eq!(used(&ledger.source.partition.counts[i]), 1);
        assert_eq!(used(&p.frames.low), charge);
        assert_eq!(used(&p.frames.low_decode_scratch), charge);
        assert_eq!(used(&p.dispatch.low), charge);
        assert!(!ledger.has_grant_candidate());
        drop(ledger.consume(&first.with_kind(Kind::Data)).unwrap());
        let second = low_request(2, 4096);
        assert!(ledger.consume(&second.with_kind(Kind::Data)).is_err());
        ledger.request(second).unwrap();
        assert_eq!(
            ledger.next_grant().unwrap(),
            Some(second.with_kind(Kind::Grant))
        );
    }
}

#[test]
fn an_already_queued_successor_gets_its_own_ordinary_grant() {
    let p = pool_with_maximum(8, 8192);
    let mut ledger = Ledger::new(p.bind(peer(1).id()).unwrap());
    let first = low_request(1, 4096).with_kind(Kind::RequestRun);
    let second = low_request(2, 4096);
    ledger.request(first).unwrap();
    ledger.request(second).unwrap();
    for req in [first, second] {
        assert_eq!(
            ledger.next_grant().unwrap(),
            Some(req.with_kind(Kind::Grant))
        );
    }
    assert!(ledger.next_grant().unwrap().is_none());
    assert!(
        ledger
            .return_advance(second.with_kind(Kind::Return))
            .is_err()
    );
    let a = ledger.consume(&first.with_kind(Kind::Data)).unwrap();
    let b = ledger.consume(&second.with_kind(Kind::Data)).unwrap();
    assert_eq!(a.scope, GrantScope::PublicGossip);
    assert_eq!(b.scope, GrantScope::Class);
}

#[test]
fn paired_sequences_never_reserve_the_sentinel_or_wrap() {
    let p = pool_with_maximum(8, 8192);
    let mut ledger = Ledger::new(p.bind(peer(1).id()).unwrap());
    let i = Class::Low.index();
    ledger.next[i] = u64::MAX - 2;
    let first = low_request(u64::MAX - 2, 4096).with_kind(Kind::RequestRun);
    let last = low_request(u64::MAX - 1, 4096);
    ledger.request(first).unwrap();
    assert_eq!(
        ledger.next_grant().unwrap(),
        Some(first.with_kind(Kind::GrantPair))
    );
    drop(ledger.consume(&first.with_kind(Kind::Data)).unwrap());
    // A malformed crossing request cannot displace the last valid credit.
    assert!(ledger.request(last.with_kind(Kind::RequestRun)).is_err());
    drop(ledger.consume(&last.with_kind(Kind::Data)).unwrap());
    assert_eq!(ledger.next[i], u64::MAX);
    assert!(ledger.request(low_request(u64::MAX, 4096)).is_err());
    assert!(ledger.request(low_request(1, 4096)).is_err());
    assert_eq!(used(&p.frames.low), 0);
}

#[test]
fn a_run_returns_only_an_exact_suffix_and_cannot_retract_committed_data() {
    for boundary in 2..=4 {
        let p = pool_with_maximum(8, 8192);
        let mut ledger = Ledger::new(p.bind(peer(1).id()).unwrap());
        let i = Class::Low.index();
        let charge = 4096 + ENVELOPE_BYTES;
        let req = low_request(1, 4096).with_kind(Kind::RequestRun);
        ledger.request(req).unwrap();
        assert_eq!(
            ledger.next_grant().unwrap(),
            Some(req.with_kind(Kind::GrantRun))
        );
        let budgets = [
            &p.class_bytes[i],
            &p.frames.low,
            &p.frames.low_decode_scratch,
            &p.dispatch.low,
        ];
        assert_eq!(used(&ledger.source.partition.counts[i]), 4);
        assert!(budgets.iter().all(|b| used(b) == 4 * charge));
        assert!(ledger.return_advance(req.with_kind(Kind::Return)).is_err());
        assert!(
            ledger
                .return_advance(low_request(boundary, 4095).with_kind(Kind::Return))
                .is_err()
        );
        assert_eq!(ledger.unspent_bytes[i], 4 * charge);
        // A heartbeat can overtake an already queued Data record.
        let handback = low_request(boundary, 4096).with_kind(Kind::Return);
        ledger.return_advance(handback).unwrap();
        assert!(ledger.return_advance(handback).is_err());
        assert!(
            ledger
                .return_advance(low_request(2, 4096).with_kind(Kind::Return))
                .is_err()
        );
        if boundary > 2 {
            assert!(ledger.request(low_request(2, 4096)).is_err());
        }
        let kept = boundary as usize - 1;
        assert_eq!(ledger.granted[i], kept);
        assert_eq!(ledger.unspent_bytes[i], kept * charge);
        assert_eq!(used(&ledger.source.partition.counts[i]), kept);
        assert!(budgets.iter().all(|b| used(b) == kept * charge));
        for seq in 1..boundary {
            let owner = ledger
                .consume(&low_request(seq, 4096).with_kind(Kind::Data))
                .unwrap();
            assert_eq!(owner.scope, GrantScope::Run);
        }
        assert!(ledger.consume(&handback.with_kind(Kind::Data)).is_err());
        assert!(budgets.iter().all(|b| used(b) == 0));
        assert_eq!(ledger.next[i], boundary);
    }
}

#[test]
fn grouped_low_permits_are_all_or_none_and_return_one_at_a_time() {
    let small = AuthenticatedSourceCredits::new(2);
    assert!(small.try_low_successors().is_none());
    let _first = small.try_receive_count(Class::Low).unwrap();
    let _second = small.try_receive_count(Class::Low).unwrap();
    assert!(small.try_receive_count(Class::Low).is_none());

    let credits = AuthenticatedSourceCredits::new(3);
    let [first, second, last] = credits.try_low_successors().unwrap();
    assert!(credits.try_receive_count(Class::Low).is_none());
    assert!(credits.try_receive_count(Class::Safety).is_some());
    drop(second);
    let replacement = credits.try_receive_count(Class::Low).unwrap();
    assert!(credits.try_receive_count(Class::Low).is_none());
    drop((first, replacement));
    assert!(credits.try_low_successors().is_none());
    drop(last);
    assert!(credits.try_low_successors().is_some());
}

#[test]
fn grouped_successors_release_each_permit_and_charge_independently() {
    let p = pool_with_maximum(8, 8192);
    let source = p.bind(peer(1).id()).unwrap();
    let i = Class::Low.index();
    let size = 4096;
    let charge = size + ENVELOPE_BYTES;
    let check = |n| {
        assert_eq!(used(&source.partition.counts[i]), n);
        for budget in [
            &p.class_bytes[i],
            &p.frames.low,
            &p.frames.low_decode_scratch,
            &p.dispatch.low,
        ] {
            assert_eq!(used(budget), n * charge);
        }
    };
    assert!(source.run_successors(0).is_none());
    assert!(source.run_successors(p.max_plaintext[i] + 1).is_none());
    check(0);
    let [first, second, third] = source.run_successors(size).unwrap();
    check(3);
    drop(second);
    check(2);
    // Only two slots are free. Failed admission cannot strand any ownership.
    assert!(source.run_successors(size).is_none());
    check(2);
    drop(third);
    check(1);
    let next = source.run_successors(size).unwrap();
    check(4);
    drop(first);
    check(3);
    drop(next);
    check(0);
}

#[test]
fn incomplete_second_pair_rolls_back_every_lease() {
    let p = pool_with_maximum(8, 8192);
    let mut ledger = Ledger::new(p.bind(peer(1).id()).unwrap());
    let i = Class::Low.index();
    let charge = 4096 + ENVELOPE_BYTES;
    let held = p
        .dispatch
        .low
        .try_reserve(p.dispatch.low.max_bytes - 3 * charge, false)
        .unwrap();
    let first = low_request(1, 4096).with_kind(Kind::RequestRun);
    ledger.request(first).unwrap();
    assert_eq!(
        ledger.next_grant().unwrap(),
        Some(first.with_kind(Kind::GrantPair))
    );
    drop(held);
    assert_eq!(ledger.granted[i], 2);
    assert_eq!(ledger.unspent_bytes[i], 2 * charge);
    assert_eq!(used(&ledger.source.partition.counts[i]), 2);
    for budget in [
        &p.class_bytes[i],
        &p.dispatch.low,
        &p.frames.low,
        &p.frames.low_decode_scratch,
    ] {
        assert_eq!(used(budget), 2 * charge);
    }
}

#[test]
fn a_run_shares_one_advance_budget_and_never_funds_the_sentinel() {
    let maximum = 32 * 1024 - ENVELOPE_BYTES;
    let p = pool_with_sources(16, maximum, 4);
    let limit = p.advance_charge / 3 - ENVELOPE_BYTES;
    let i = Class::Low.index();
    for (start, length, kind) in [
        (1, limit + 1, Kind::GrantPair),
        (u64::MAX - 3, limit, Kind::GrantPair),
        (u64::MAX - 4, limit, Kind::GrantRun),
    ] {
        let mut ledger = Ledger::new(p.bind(peer(1).id()).unwrap());
        ledger.next[i] = start;
        let req = low_request(start, length).with_kind(Kind::RequestRun);
        ledger.request(req).unwrap();
        assert_eq!(ledger.next_grant().unwrap(), Some(req.with_kind(kind)));
        let count = if kind == Kind::GrantRun { 4 } else { 2 };
        for seq in start..start + count {
            drop(
                ledger
                    .consume(&low_request(seq, length).with_kind(Kind::Data))
                    .unwrap(),
            );
        }
        assert_eq!(ledger.next[i], start + count);
        assert_eq!(ledger.unspent_bytes[i], 0);
        assert_eq!(used(&p.frames.low), 0);
    }
}
