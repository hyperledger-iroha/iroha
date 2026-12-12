//! Group key distribution, listener isolation, signing and rekey boundaries.

use std::time::Duration;

use super::*;
use crate::kaigi::tests::{account, connect, key, network, room, roster};
use iroha_data_model::kaigi::{KaigiParticipantCommitment, scalar::KaigiAuthorizationScalarV1};

fn three(host: &KeyPair, a: &KeyPair, b: &KeyPair) -> KaigiRecord {
    let mut call = room(host, a);
    call.participants.push(account(b));
    call.participants.sort();
    call
}

fn start(
    view: KaigiMediaView<'_>,
    speaker: &KeyPair,
    a: &KeyPair,
    b: &KeyPair,
) -> (KaigiGroupPublisher, KaigiGroupReceiver, KaigiGroupReceiver) {
    let (sa, mut va) = connect(view, speaker, a);
    let (sb, mut vb) = connect(view, speaker, b);
    let (tx, updates) = KaigiGroupPublisher::start(
        view,
        speaker,
        vec![(a.public_key().clone(), sa), (b.public_key().clone(), sb)],
    )
    .unwrap();
    assert_eq!(updates.len(), 2);
    assert_eq!(&updates[0].recipient, a.public_key());
    assert_eq!(&updates[1].recipient, b.public_key());
    assert_ne!(updates[0].wire, updates[1].wire);
    assert!(
        KaigiGroupReceiver::accept(
            view,
            speaker.public_key(),
            a.public_key(),
            &mut va,
            &updates[1].wire
        )
        .is_err()
    );
    let ra = KaigiGroupReceiver::accept(
        view,
        speaker.public_key(),
        a.public_key(),
        &mut va,
        &updates[0].wire,
    )
    .unwrap();
    let rb = KaigiGroupReceiver::accept(
        view,
        speaker.public_key(),
        b.public_key(),
        &mut vb,
        &updates[1].wire,
    )
    .unwrap();
    assert!(matches!(
        KaigiGroupReceiver::accept(
            view,
            speaker.public_key(),
            a.public_key(),
            &mut va,
            &updates[0].wire
        ),
        Err(KaigiMediaError::Rekey)
    ));
    assert_eq!(vb.open(view, &[]), Err(KaigiMediaError::Rekey));
    (tx, ra, rb)
}

#[test]
fn single_ciphertext_reaches_host_and_member_and_tolerates_loss() {
    let (host, speaker, other) = (key(1), KeyPair::try_random().unwrap(), key(3));
    let state = roster(&three(&host, &speaker, &other), 7);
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
    let state = roster(&three(&speaker, &a, &b), 1);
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
    let state = roster(&three(&speaker, &a, &b), 1);
    let view = state.at(20);
    let to = |viewer: &KeyPair| {
        (
            viewer.public_key().clone(),
            connect(view, &speaker, viewer).0,
        )
    };
    let new = |channels| KaigiGroupPublisher::start(view, &speaker, channels);
    for invalid in [
        vec![],
        vec![to(&a)],
        vec![to(&a), to(&a)],
        vec![to(&b), (b.public_key().clone(), to(&a).1)],
        vec![
            to(&a),
            (b.public_key().clone(), connect(view, &b, &speaker).1),
        ],
        vec![to(&a), to(&b), to(&b)],
    ] {
        assert!(matches!(new(invalid), Err(KaigiMediaError::Membership)));
    }
    let mut used = to(&b);
    used.1.seal(view, b"already used").unwrap();
    assert!(matches!(
        new(vec![to(&a), used]),
        Err(KaigiMediaError::Rekey)
    ));
    let fresh = roster(&three(&speaker, &a, &b), 2);
    assert!(matches!(
        KaigiGroupPublisher::start(fresh.at(21), &speaker, vec![to(&a), to(&b)]),
        Err(KaigiMediaError::Rekey)
    ));
}

#[test]
fn invalid_key_packet_never_consumes_valid_viewer_keys() {
    let (speaker, a) = (key(1), key(2));
    let state = roster(&room(&speaker, &a), 1);
    let view = state.at(20);
    let (sa, mut va) = connect(view, &speaker, &a);
    let (mut tx, updates) =
        KaigiGroupPublisher::start(view, &speaker, vec![(a.public_key().clone(), sa)]).unwrap();
    let wire = &updates[0].wire;
    let mut accept = |bytes: &[u8]| {
        KaigiGroupReceiver::accept(view, speaker.public_key(), a.public_key(), &mut va, bytes)
    };
    assert!(accept(&wire[..wire.len() - 1]).is_err());
    assert!(accept(&vec![0; MAX_WIRE_BYTES + 1]).is_err());
    for change in 0..6 {
        let mut packet: KeyPacket = norito::decode_canonical(wire).unwrap();
        match change {
            0 => packet.issued_ms -= 1,
            1 => packet.update.valid_from_segment += 1,
            2 => packet.update.gck_wrapped[NONCE_BYTES] ^= 1,
            3 => packet.update.gck_wrapped.clear(),
            4 => packet.signing_key = a.public_key().clone(),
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
    let mut call = three(&host, &a, &b);
    let state = roster(&call, 1);
    let view = state.at(20);
    let (mut tx, mut ra, mut rb) = start(view, &host, &a, &b);
    let packet = tx.seal(view, b"before").unwrap();
    assert!(call.remove_participant(&account(&b)));
    let reduced = roster(&call, 2);
    let now = reduced.at(21);
    assert_eq!(tx.seal(now, b"after"), Err(KaigiMediaError::Rekey));
    assert_eq!(ra.open(now, &packet), Err(KaigiMediaError::Rekey));
    assert_eq!(ra.open(view, &packet), Err(KaigiMediaError::Rekey));
    assert!(KaigiMediaOffer::start(now, &host, b.public_key()).is_err());
    let (sa, mut va) = connect(now, &host, &a);
    let (mut fresh, updates) =
        KaigiGroupPublisher::start(now, &host, vec![(a.public_key().clone(), sa)]).unwrap();
    let mut current = KaigiGroupReceiver::accept(
        now,
        host.public_key(),
        a.public_key(),
        &mut va,
        &updates[0].wire,
    )
    .unwrap();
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
}

#[test]
fn group_uses_both_clocks_and_the_combined_payload_budget() {
    let (host, a, b) = (key(1), key(2), key(3));
    let state = roster(&three(&host, &a, &b), 1);
    let view = state.at(20);
    let (mut tx, mut ra, mut rb) = start(view, &host, &a, &b);
    tx.epoch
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
fn private_epoch_counts_evictions_and_same_set_rejoins_but_ignores_reports() {
    let (host, a, b) = (key(1), key(2), key(3));
    let mut call = three(&host, &a, &b);
    let snapshot = |call: &KaigiRecord| {
        KaigiMediaRoster::from_private_record(network(1), call, |id| Some(id.clone()))
    };
    assert!(snapshot(&call).is_err());
    let commitment = |n| KaigiParticipantCommitment {
        commitment: KaigiAuthorizationScalarV1::from_le_bytes([n; 32]).unwrap(),
    };
    call.privacy_mode = KaigiPrivacyMode::ZkRosterV1;
    call.host_commitment = Some(commitment(1));
    call.participants.clear();
    for (member, n) in [(&a, 2), (&b, 3)] {
        call.private_participation
            .commit_join(&account(member), 1, commitment(n).commitment)
            .unwrap();
        call.push_commitment(commitment(n));
    }
    let state = snapshot(&call).unwrap();
    assert_eq!(state.digest, roster(&call, 3).digest);
    let (mut tx, mut ra, mut rb) = start(state.at(20), &host, &a, &b);
    call.total_duration_ms = 1;
    call.segments_recorded = 1;
    call.usage_commitments.push(commitment(4).commitment);
    let report = snapshot(&call).unwrap();
    assert_eq!(state.digest, report.digest);
    let frame = tx.seal(report.at(21), b"same roster").unwrap();
    assert_eq!(ra.open(report.at(21), &frame).unwrap(), b"same roster");
    call.private_participation
        .commit_leave(&account(&b), 1, commitment(3).commitment)
        .unwrap();
    assert!(call.remove_commitment(&commitment(3)));
    assert_eq!(snapshot(&call).unwrap().digest, roster(&call, 4).digest);
    call.private_participation
        .commit_join(&account(&b), 2, commitment(5).commitment)
        .unwrap();
    call.push_commitment(commitment(5));
    let rejoined = snapshot(&call).unwrap();
    assert_eq!(rejoined.digest, roster(&call, 5).digest);
    assert_eq!(
        rb.open(rejoined.at(22), &frame),
        Err(KaigiMediaError::Rekey)
    );
    assert_eq!(
        tx.seal(rejoined.at(22), b"expired"),
        Err(KaigiMediaError::Rekey)
    );
}
