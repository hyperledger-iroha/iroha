//! Group key distribution, listener isolation, signing and rekey boundaries.

use std::time::Duration;

use super::*;
use crate::kaigi::tests::{Room, account, connect, empty_room, identity, key, room};

fn start(
    view: KaigiMediaView<'_>,
    speaker: &KeyPair,
    a: &KeyPair,
    b: &KeyPair,
) -> (KaigiGroupPublisher, KaigiGroupReceiver, KaigiGroupReceiver) {
    let (sa, mut va) = connect(view, speaker, a);
    let (sb, mut vb) = connect(view, speaker, b);
    let speaker = identity(speaker);
    let (tx, updates) = KaigiGroupPublisher::start(view, &speaker, vec![sa, sb], &[]).unwrap();
    assert_eq!(updates.len(), 2);
    let to = |viewer: &KeyPair| package(&updates, viewer);
    assert_ne!(to(a), to(b));
    assert!(KaigiGroupReceiver::accept(view, speaker.owner(), &mut va, to(b)).is_err());
    // The listener knows which speaker it expects, whatever channel it picks.
    assert!(matches!(
        KaigiGroupReceiver::accept(view, &account(b), &mut va, to(a)),
        Err(KaigiMediaError::Membership)
    ));
    let ra = KaigiGroupReceiver::accept(view, speaker.owner(), &mut va, to(a)).unwrap();
    let rb = KaigiGroupReceiver::accept(view, speaker.owner(), &mut vb, to(b)).unwrap();
    assert_eq!(ra.publisher(), speaker.owner());
    assert!(matches!(
        KaigiGroupReceiver::accept(view, speaker.owner(), &mut va, to(a)),
        Err(KaigiMediaError::Rekey)
    ));
    assert_eq!(vb.open(view, &[]), Err(KaigiMediaError::Rekey));
    (tx, ra, rb)
}

/// The one package addressed to `viewer`.
fn package<'a>(updates: &'a [KaigiGroupDelivery], viewer: &KeyPair) -> &'a [u8] {
    let owner = account(viewer);
    let mut addressed = updates.iter().filter(|update| update.recipient == owner);
    let update = addressed.next().expect("a package for the listener");
    assert!(addressed.next().is_none());
    &update.wire
}

/// Shake hands with one more listener and return both ends.
fn link(
    view: KaigiMediaView<'_>,
    speaker: &KeyPair,
    viewer: &KeyPair,
) -> (Vec<KaigiMediaSession>, KaigiMediaSession) {
    let (sending, receiving) = connect(view, speaker, viewer);
    (vec![sending], receiving)
}

#[test]
fn single_ciphertext_reaches_host_and_member_and_tolerates_loss() {
    let (host, speaker, other) = (key(1), KeyPair::try_random().unwrap(), key(3));
    let state = room(&host, &[&speaker, &other]).roster();
    let view = state.at(20);
    let (mut tx, mut a, mut b) = start(view, &speaker, &host, &other);
    let first = tx.seal(view, b"first").unwrap();
    assert_eq!(a.open(view, &first).unwrap(), b"first");
    let payload = vec![17; KAIGI_MEDIA_MAX_BYTES];
    let second = tx.seal(view, &payload).unwrap();
    assert!(second.len() <= MAX_WIRE_BYTES);
    assert!(!second.windows(64).any(|bytes| bytes == &payload[..64]));
    for rx in [&mut a, &mut b] {
        assert_eq!(rx.open(view, &second).unwrap(), payload);
        assert_eq!(rx.open(view, &first), Err(KaigiMediaError::Replay));
        assert_eq!(rx.open(view, &second), Err(KaigiMediaError::Replay));
    }
    assert_eq!(tx.seal(view, b""), Err(KaigiMediaError::Frame));
    assert_eq!(
        tx.seal(view, &vec![0; KAIGI_MEDIA_MAX_BYTES + 1]),
        Err(KaigiMediaError::Frame)
    );
}

#[test]
fn possession_of_group_key_does_not_confer_speaker_authority() {
    let (speaker, a, b) = (key(1), key(2), key(3));
    let state = room(&speaker, &[&a, &b]).roster();
    let view = state.at(20);
    let (mut tx, mut dishonest, mut listener) = start(view, &speaker, &a, &b);
    // Produce a valid AEAD ciphertext with the same shared secret, then
    // attempt to substitute a listener's signature for the speaker's.
    let frame = dishonest.epoch.encrypt(b"forgery", |k| k).unwrap();
    let signature = Signature::try_new(
        a.private_key(),
        &signed_digest(&dishonest.epoch.channel, &frame).unwrap(),
    )
    .unwrap();
    let fake = encode(&SignedFrame { frame, signature }).unwrap();
    assert_eq!(
        listener.open(view, &fake),
        Err(KaigiMediaError::Authentication)
    );
    let honest = tx.seal(view, b"first").unwrap();
    let mut altered: SignedFrame = norito::decode_canonical(&honest).unwrap();
    altered.frame.sequence = u64::MAX;
    assert_eq!(
        listener.open(view, &encode(&altered).unwrap()),
        Err(KaigiMediaError::Authentication)
    );
    assert_eq!(listener.open(view, &honest).unwrap(), b"first");
    let (mut next, ..) = start(view, &speaker, &a, &b);
    let foreign = next.seal(view, b"new channel").unwrap();
    assert_eq!(
        listener.open(view, &foreign),
        Err(KaigiMediaError::Authentication)
    );
}

#[test]
fn distribution_requires_one_fresh_outbound_channel_per_other_signer() {
    let (speaker, a, b) = (key(1), key(2), key(3));
    let mut room = room(&speaker, &[&a, &b]);
    let state = room.roster();
    let view = state.at(20);
    let to = |viewer: &KeyPair| connect(view, &speaker, viewer).0;
    let new = |channels| KaigiGroupPublisher::start(view, &identity(&speaker), channels, &[]);
    for invalid in [
        vec![],
        vec![to(&a)],
        vec![to(&a), to(&a)],
        vec![to(&b), to(&b)],
        // The listener's end of a channel that `b` opened.
        vec![to(&a), connect(view, &b, &speaker).1],
        // A channel between two other seats.
        vec![to(&a), connect(view, &a, &b).0],
        vec![to(&a), to(&b), to(&b)],
    ] {
        assert!(matches!(new(invalid), Err(KaigiMediaError::Membership)));
    }
    let mut used = to(&b);
    used.seal(view, b"already used").unwrap();
    assert!(matches!(
        new(vec![to(&a), used]),
        Err(KaigiMediaError::Rekey)
    ));
    let stale = vec![to(&a), to(&b)];
    room.call.epoch += 1;
    let fresh = room.roster();
    assert!(matches!(
        KaigiGroupPublisher::start(fresh.at(21), &identity(&speaker), stale, &[]),
        Err(KaigiMediaError::Rekey)
    ));
}

#[test]
fn invalid_key_packet_never_consumes_valid_viewer_keys() {
    let (speaker, a) = (key(1), key(2));
    let state = room(&speaker, &[&a]).roster();
    let view = state.at(20);
    let (sa, mut va) = connect(view, &speaker, &a);
    let (mut tx, updates) =
        KaigiGroupPublisher::start(view, &identity(&speaker), vec![sa], &[]).unwrap();
    let wire = &updates[0].wire;
    let mut accept =
        |bytes: &[u8]| KaigiGroupReceiver::accept(view, &account(&speaker), &mut va, bytes);
    assert!(accept(&wire[..wire.len() - 1]).is_err());
    assert!(accept(&vec![0; MAX_WIRE_BYTES + 1]).is_err());
    for change in 0..7 {
        let mut packet: KeyPacket = norito::decode_canonical(wire).unwrap();
        match change {
            0 => packet.issued_ms -= 1,
            1 => packet.update.valid_from_segment += 1,
            2 => packet.update.gck_wrapped[NONCE_BYTES] ^= 1,
            3 => packet.update.gck_wrapped.clear(),
            4 => packet.signing_key = a.public_key().clone(),
            5 => packet.update.content_key_id += 1,
            _ => packet.issued_ms += 1,
        }
        assert!(accept(&encode(&packet).unwrap()).is_err());
    }
    let mut rx = accept(wire).unwrap();
    let packet = tx.seal(view, b"authenticated").unwrap();
    assert_eq!(rx.open(view, &packet).unwrap(), b"authenticated");
}

#[test]
fn departure_revokes_old_keys_and_new_distribution_excludes_former_listener() {
    let (host, a, b) = (key(1), key(2), key(3));
    let mut room = room(&host, &[&a, &b]);
    let state = room.roster();
    let view = state.at(20);
    let (mut tx, mut ra, mut rb) = start(view, &host, &a, &b);
    let packet = tx.seal(view, b"before").unwrap();
    room.leave(&account(&b));
    let reduced = room.roster();
    let now = reduced.at(21);
    assert_eq!(tx.seal(now, b"after"), Err(KaigiMediaError::Rekey));
    assert_eq!(ra.open(now, &packet), Err(KaigiMediaError::Rekey));
    assert_eq!(ra.open(view, &packet), Err(KaigiMediaError::Rekey));
    assert!(KaigiMediaOffer::start(now, &identity(&host), &account(&b)).is_err());
    let (sa, mut va) = connect(now, &host, &a);
    let (mut fresh, updates) =
        KaigiGroupPublisher::start(now, &identity(&host), vec![sa], &[]).unwrap();
    let mut current =
        KaigiGroupReceiver::accept(now, &account(&host), &mut va, &updates[0].wire).unwrap();
    let fresh_packet = fresh.seal(now, b"after").unwrap();
    assert_eq!(current.open(now, &fresh_packet).unwrap(), b"after");
    // Even with the old roster and key the departed member cannot open new media.
    assert_eq!(
        rb.open(view, &fresh_packet),
        Err(KaigiMediaError::Authentication)
    );
    fresh.revoke();
    current.revoke();
    assert_eq!(fresh.seal(now, b"late"), Err(KaigiMediaError::Rekey));
    assert_eq!(current.open(now, &packet), Err(KaigiMediaError::Rekey));
    // Revoking also ends the links.
    assert_eq!(fresh.unlinked(now, Duration::MAX).unwrap(), [account(&a)]);
    assert_eq!(
        current.rekey(now, &updates[0].wire),
        Err(KaigiMediaError::Rekey)
    );
}

#[test]
fn a_changed_room_needs_handshakes_only_with_the_people_who_changed() {
    let (host, a, b, c) = (key(1), key(2), key(3), key(4));
    let speaker = identity(&host);
    let mut room = room(&host, &[&a, &b]);
    let before = room.roster();
    let (mut tx, mut ra, mut rb) = start(before.at(20), &host, &a, &b);
    let old = tx.seal(before.at(20), b"before").unwrap();

    room.join(account(&c), Some(c.public_key()));
    let joined = room.roster();
    let view = joined.at(21);
    assert_eq!(tx.seal(view, b"late key"), Err(KaigiMediaError::Rekey));
    assert_eq!(tx.unlinked(view, Duration::MAX).unwrap(), [account(&c)]);
    // Nobody gets a key while the newcomer has none.
    assert!(matches!(
        tx.rekey(view, &speaker, vec![], &[]),
        Err(KaigiMediaError::Rekey)
    ));
    let (fresh, mut vc) = link(view, &host, &c);
    let updates = tx.rekey(view, &speaker, fresh, &[]).unwrap();
    assert_eq!(updates.len(), 3);
    ra.rekey(view, package(&updates, &a)).unwrap();
    rb.rekey(view, package(&updates, &b)).unwrap();
    let mut rc =
        KaigiGroupReceiver::accept(view, speaker.owner(), &mut vc, package(&updates, &c)).unwrap();
    let frame = tx.seal(view, b"together").unwrap();
    for rx in [&mut ra, &mut rb, &mut rc] {
        assert_eq!(rx.open(view, &frame).unwrap(), b"together");
        // Neither the newcomer nor anyone else can go back.
        assert_eq!(rx.open(view, &old), Err(KaigiMediaError::Authentication));
    }

    room.leave(&account(&b));
    let left = room.roster();
    let now = left.at(22);
    assert!(tx.unlinked(now, Duration::MAX).unwrap().is_empty());
    let updates = tx.rekey(now, &speaker, vec![], &[]).unwrap();
    let recipients: Vec<_> = updates.iter().map(|update| &update.recipient).collect();
    assert_eq!(recipients.len(), 2);
    assert!(!recipients.contains(&&account(&b)));
    ra.rekey(now, package(&updates, &a)).unwrap();
    rc.rekey(now, package(&updates, &c)).unwrap();
    let frame = tx.seal(now, b"without b").unwrap();
    assert_eq!(ra.open(now, &frame).unwrap(), b"without b");
    assert_eq!(rc.open(now, &frame).unwrap(), b"without b");
    // The departed member holds the last roster, its key and its link. None of them helps.
    assert_eq!(rb.open(view, &frame), Err(KaigiMediaError::Authentication));
    for update in &updates {
        assert!(rb.rekey(view, &update.wire).is_err());
        assert_eq!(rb.rekey(now, &update.wire), Err(KaigiMediaError::Rekey));
    }
}

#[test]
fn a_link_ends_with_a_changed_seat_and_never_serves_an_older_view() {
    let (host, a, b) = (key(1), key(2), key(3));
    let speaker = identity(&host);
    let base = room(&host, &[&a, &b]);
    let before = base.roster();
    let after = |change: fn(&mut Room)| {
        let mut room = base.clone();
        change(&mut room);
        room.roster()
    };
    // Between two reads the member left and returned, or changed its key.
    for changed in [
        after(|room| {
            room.leave(&account(&key(3)));
            room.join(account(&key(3)), Some(key(3).public_key()));
        }),
        after(|room| room.set_key(&account(&key(3)), Some(key(7).public_key()))),
    ] {
        let (mut tx, ..) = start(before.at(20), &host, &a, &b);
        let now = changed.at(21);
        assert_eq!(tx.unlinked(now, Duration::MAX).unwrap(), [account(&b)]);
        assert!(tx.rekey(now, &speaker, vec![], &[]).is_err());
    }
    // Withdrawing the key silences the member and needs no handshake.
    let silent = after(|room| room.set_key(&account(&key(3)), None));
    let (mut tx, mut ra, _) = start(before.at(20), &host, &a, &b);
    let updates = tx.rekey(silent.at(21), &speaker, vec![], &[]).unwrap();
    assert_eq!(updates.len(), 1);
    ra.rekey(silent.at(21), &updates[0].wire).unwrap();
    // An older roster must not bring the member back.
    let old = before.at(22);
    assert_eq!(tx.unlinked(old, Duration::MAX).unwrap().len(), 2);
    assert!(tx.rekey(old, &speaker, vec![], &[]).is_err());
    assert_eq!(ra.rekey(old, &updates[0].wire), Err(KaigiMediaError::Rekey));
    // The speaker's own seat is one of the two as well.
    let (mut tx, ..) = start(before.at(20), &host, &a, &b);
    let own = after(|room| {
        let host = room.call.host.clone();
        room.set_key(&host, Some(key(8).public_key()));
    });
    assert_eq!(tx.unlinked(own.at(21), Duration::MAX).unwrap().len(), 2);
    assert!(matches!(
        tx.rekey(own.at(21), &speaker, vec![], &[]),
        Err(KaigiMediaError::MediaKey)
    ));
    assert!(matches!(
        tx.rekey(before.at(21), &identity(&a), vec![], &[]),
        Err(KaigiMediaError::Membership)
    ));
    // Alone in the room there is nobody to speak to.
    let empty = after(|room| {
        room.leave(&account(&key(2)));
        room.leave(&account(&key(3)));
    });
    assert!(matches!(
        tx.rekey(empty.at(21), &speaker, vec![], &[]),
        Err(KaigiMediaError::Membership)
    ));
}

#[test]
fn a_link_ends_with_its_age_by_either_clock() {
    let (host, a, b) = (key(1), key(2), key(3));
    let state = room(&host, &[&a, &b]).roster();
    let speaker = identity(&host);
    let (mut tx, mut ra, _) = start(state.at(20), &host, &a, &b);
    let limit = 20 + SessionCadence::DURATION_BUDGET_MS;
    assert!(
        tx.unlinked(state.at(limit), Duration::MAX)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        tx.unlinked(state.at(limit + 1), Duration::MAX)
            .unwrap()
            .len(),
        2
    );
    // Ask early to renew a few at a time.
    assert_eq!(
        tx.unlinked(state.at(1_021), Duration::from_secs(1))
            .unwrap()
            .len(),
        2
    );
    let old = Duration::from_millis(SessionCadence::DURATION_BUDGET_MS + 1);
    let link = tx.links.get_mut(&account(&b)).unwrap();
    link.started -= old;
    let view = state.at(30);
    assert_eq!(tx.unlinked(view, Duration::MAX).unwrap(), [account(&b)]);
    // Renewing one link leaves the others alone, and a listener cannot stretch its own.
    let (fresh, _) = self::link(view, &host, &b);
    let updates = tx.rekey(view, &speaker, fresh, &[]).unwrap();
    ra.link.started -= old;
    assert_eq!(
        ra.rekey(view, package(&updates, &a)),
        Err(KaigiMediaError::Rekey)
    );
    // The speaker stops with its oldest link, so listeners never wait for a key in vain.
    tx.links.get_mut(&account(&a)).unwrap().started -= Duration::from_secs(290);
    tx.rekey(view, &speaker, vec![], &[]).unwrap();
    tx.seal(view, b"still in time").unwrap();
    tx.stream.epoch.started -= Duration::from_secs(11);
    assert_eq!(tx.seal(view, b"late"), Err(KaigiMediaError::Rekey));
}

#[test]
fn key_packages_are_ordered_bound_to_the_roster_and_harmless_when_wrong() {
    let (host, a, b, c) = (key(1), key(2), key(3), key(4));
    let speaker = identity(&host);
    let mut room = room(&host, &[&a, &b]);
    let state = room.roster();
    let view = state.at(20);
    let (mut tx, mut ra, mut rb) = start(view, &host, &a, &b);
    // A spent payload budget needs a new key, but no handshake.
    tx.stream
        .epoch
        .cadence
        .set_total_payload_bytes(SessionCadence::PAYLOAD_BUDGET_BYTES);
    assert_eq!(tx.seal(view, b"x"), Err(KaigiMediaError::Rekey));
    let second = tx.rekey(view, &speaker, vec![], &[]).unwrap();
    let third = tx.rekey(view, &speaker, vec![], &[]).unwrap();
    // A package for another listener, or a changed one, changes nothing.
    assert!(ra.rekey(view, package(&third, &b)).is_err());
    let read = |viewer| -> KeyPacket { norito::decode_canonical(package(&third, viewer)).unwrap() };
    let mut later = read(&a);
    later.update.content_key_id += 1;
    // Each certificate is for one link. Another listener's vouches for the same key and signer.
    let mut foreign = read(&a);
    foreign.certificate = read(&b).certificate;
    for forged in [later, foreign] {
        assert_eq!(
            ra.rekey(view, &encode(&forged).unwrap()),
            Err(KaigiMediaError::Authentication)
        );
    }
    // Lost and overtaken packages are fine. Going back is not.
    ra.rekey(view, package(&third, &a)).unwrap();
    for stale in [&second, &third] {
        assert_eq!(
            ra.rekey(view, package(stale, &a)),
            Err(KaigiMediaError::Replay)
        );
    }
    let frame = tx.seal(view, b"third key").unwrap();
    assert_eq!(ra.open(view, &frame).unwrap(), b"third key");
    assert_eq!(rb.open(view, &frame), Err(KaigiMediaError::Authentication));
    // A listener that has not read the new roster cannot use its key, and loses nothing.
    room.join(account(&c), Some(c.public_key()));
    let joined = room.roster();
    let now = joined.at(21);
    let (fresh, _) = link(now, &host, &c);
    let fourth = tx.rekey(now, &speaker, fresh, &[]).unwrap();
    assert_eq!(
        rb.rekey(state.at(21), package(&fourth, &b)),
        Err(KaigiMediaError::Authentication)
    );
    rb.rekey(now, package(&fourth, &b)).unwrap();
    let frame = tx.seal(now, b"fourth key").unwrap();
    assert_eq!(rb.open(now, &frame).unwrap(), b"fourth key");
}

#[test]
fn a_silent_member_stops_nobody_and_can_come_in_later() {
    let (host, a, b) = (key(1), key(2), key(3));
    let speaker = identity(&host);
    let mut room = room(&host, &[&a, &b]);
    let state = room.roster();
    let view = state.at(20);
    let (sa, mut va) = connect(view, &host, &a);
    // Leaving somebody out is always a decision, never an accident.
    let absent = [account(&b)];
    let (mut tx, updates) = KaigiGroupPublisher::start(view, &speaker, vec![sa], &absent).unwrap();
    assert_eq!(updates.len(), 1);
    let mut ra =
        KaigiGroupReceiver::accept(view, speaker.owner(), &mut va, &updates[0].wire).unwrap();
    let first = tx.seal(view, b"without b").unwrap();
    assert_eq!(ra.open(view, &first).unwrap(), b"without b");
    assert_eq!(tx.unlinked(view, Duration::MAX).unwrap(), absent);
    // The late member gets the present key. The others keep listening.
    let (sb, mut vb) = connect(view, &host, &b);
    let late = tx.admit(view, sb).unwrap();
    assert_eq!(late.recipient, account(&b));
    let mut rb = KaigiGroupReceiver::accept(view, speaker.owner(), &mut vb, &late.wire).unwrap();
    let second = tx.seal(view, b"with b").unwrap();
    for rx in [&mut ra, &mut rb] {
        assert_eq!(rx.open(view, &second).unwrap(), b"with b");
    }
    assert!(tx.unlinked(view, Duration::MAX).unwrap().is_empty());
    // A member that lost its receiver comes back the same way.
    let (sb, mut vb) = connect(view, &host, &b);
    let again = tx.admit(view, sb).unwrap();
    let mut rb = KaigiGroupReceiver::accept(view, speaker.owner(), &mut vb, &again.wire).unwrap();
    let third = tx.seal(view, b"again").unwrap();
    assert_eq!(rb.open(view, &third).unwrap(), b"again");
    // Renewing a link under the same group key does not reopen the past.
    let (sa, mut va) = connect(view, &host, &a);
    let renewal = tx.admit(view, sa).unwrap();
    assert!(ra.renew(view, &mut va, &again.wire).is_err());
    ra.renew(view, &mut va, &renewal.wire).unwrap();
    for old in [&first, &second] {
        assert_eq!(ra.open(view, old), Err(KaigiMediaError::Replay));
    }
    assert_eq!(ra.open(view, &third).unwrap(), b"again");
    // Admission is for this speaker, this roster and a sending channel.
    assert!(matches!(
        tx.admit(view, connect(view, &a, &b).0),
        Err(KaigiMediaError::Membership)
    ));
    assert!(matches!(
        tx.admit(view, connect(view, &a, &host).1),
        Err(KaigiMediaError::Membership)
    ));
    room.leave(&account(&b));
    let left = room.roster();
    let (sa, _) = connect(left.at(21), &host, &a);
    assert!(matches!(
        tx.admit(left.at(21), sa),
        Err(KaigiMediaError::Rekey)
    ));
    // A speaker can start before anybody answered.
    let (mut early, updates) =
        KaigiGroupPublisher::start(left.at(21), &speaker, vec![], &[account(&a)]).unwrap();
    assert!(updates.is_empty());
    early.seal(left.at(21), b"to nobody yet").unwrap();
}

#[test]
fn a_join_costs_a_large_room_one_handshake() {
    // A post-quantum speaker, whose own signature takes more than three kilobytes.
    let host = KeyPair::try_random().unwrap();
    assert_eq!(host.private_key().algorithm(), Algorithm::MlDsa);
    let speaker = identity(&host);
    let mut room = empty_room(&host, KaigiPrivacyMode::Transparent);
    let listeners: Vec<_> = (2..=60).map(key).collect();
    for listener in &listeners {
        room.join(account(listener), Some(listener.public_key()));
    }
    let state = room.roster();
    let view = state.at(20);
    let channels = listeners
        .iter()
        .map(|listener| connect(view, &host, listener).0)
        .collect();
    let (mut tx, first) = KaigiGroupPublisher::start(view, &speaker, channels, &[]).unwrap();
    assert_eq!(first.len(), listeners.len());
    for seed in 61..=70 {
        let newcomer = key(seed);
        room.join(account(&newcomer), Some(newcomer.public_key()));
        let state = room.roster();
        let view = state.at(20);
        assert_eq!(
            tx.unlinked(view, Duration::MAX).unwrap(),
            [account(&newcomer)]
        );
        let (fresh, _) = link(view, &host, &newcomer);
        let updates = tx.rekey(view, &speaker, fresh, &[]).unwrap();
        assert_eq!(updates.len(), usize::from(seed) - 1);
        // Small enough to send to a full room after every change.
        assert!(updates.iter().all(|update| update.wire.len() < 512));
    }
}

#[test]
fn group_uses_both_clocks_and_the_combined_payload_budget() {
    let (host, a, b) = (key(1), key(2), key(3));
    let state = room(&host, &[&a, &b]).roster();
    let view = state.at(20);
    let (mut tx, mut ra, mut rb) = start(view, &host, &a, &b);
    tx.stream
        .epoch
        .cadence
        .set_total_payload_bytes(SessionCadence::PAYLOAD_BUDGET_BYTES - 1);
    let last = tx.seal(view, b"x").unwrap();
    assert_eq!(tx.seal(view, b"x"), Err(KaigiMediaError::Rekey));
    ra.epoch.started -= Duration::from_millis(SessionCadence::DURATION_BUDGET_MS + 1);
    assert_eq!(ra.open(view, &last), Err(KaigiMediaError::Rekey));
    assert_eq!(
        rb.open(state.at(21 + SessionCadence::DURATION_BUDGET_MS), &last),
        Err(KaigiMediaError::Rekey)
    );
}

#[test]
fn an_epoch_counts_evictions_and_same_set_rejoins_but_ignores_reports() {
    let (host, a, b) = (key(1), key(2), key(3));
    let mut room = empty_room(&host, KaigiPrivacyMode::ZkRosterV1);
    for member in [&a, &b] {
        room.join(account(member), Some(member.public_key()));
    }
    let state = room.roster();
    let (mut tx, mut ra, mut rb) = start(state.at(20), &host, &a, &b);
    room.call.total_duration_ms = 1;
    room.call.segments_recorded = 1;
    room.call.title = Some("a new title".into());
    let report = room.roster();
    assert_eq!(state.digest, report.digest);
    let frame = tx.seal(report.at(21), b"same roster").unwrap();
    assert_eq!(ra.open(report.at(21), &frame).unwrap(), b"same roster");
    room.leave(&account(&b));
    let left = room.roster();
    assert_ne!(left.digest, report.digest);
    room.join(account(&b), Some(b.public_key()));
    let rejoined = room.roster();
    assert_ne!(rejoined.digest, report.digest);
    assert_ne!(rejoined.digest, left.digest);
    assert_eq!(
        rb.open(rejoined.at(22), &frame),
        Err(KaigiMediaError::Rekey)
    );
    assert_eq!(
        tx.seal(rejoined.at(22), b"expired"),
        Err(KaigiMediaError::Rekey)
    );
}
