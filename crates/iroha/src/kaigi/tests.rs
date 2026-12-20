//! Kaigi pairwise transport and trusted membership transition tests.

use std::{net::UdpSocket, time::Duration};

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::kaigi::prelude::*;
use iroha_model_base::domain::DomainId;

use super::*;

pub(super) fn network(n: u8) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([n; 32])))
}

pub(super) fn key(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap()
}

pub(super) fn account(key: &KeyPair) -> AccountId {
    AccountId::new(key.public_key().clone())
}

pub(super) fn room(host: &KeyPair, member: &KeyPair) -> KaigiRecord {
    let id = KaigiId::new(
        DomainId::try_new("kaigi", "universal").unwrap(),
        "meeting".parse().unwrap(),
    );
    let mut call = KaigiRecord::from_new(&NewKaigi::with_defaults(id, account(host)), 10);
    call.participants.push(account(member));
    call
}

pub(super) fn roster(call: &KaigiRecord, epoch: u64) -> KaigiMediaRoster {
    KaigiMediaRoster::from_committed(network(1), call, NonZeroU64::new(epoch).unwrap(), |id| {
        Some(id.clone())
    })
    .unwrap()
}

pub(super) fn connect(
    view: KaigiMediaView<'_>,
    host: &KeyPair,
    member: &KeyPair,
) -> (KaigiMediaSession, KaigiMediaSession) {
    let (pending, offer) = KaigiMediaOffer::start(view, host, member.public_key()).unwrap();
    let (receiver, answer) =
        KaigiMediaSession::accept(view, member, host.public_key(), &offer).unwrap();
    (pending.finish(view, &answer).unwrap(), receiver)
}

fn send(from: &UdpSocket, to: &UdpSocket, wire: &[u8]) -> Vec<u8> {
    let mut buf = vec![0; MAX_WIRE_BYTES];
    assert_eq!(
        from.send_to(wire, to.local_addr().unwrap()).unwrap(),
        wire.len()
    );
    let (n, addr) = to.recv_from(&mut buf).unwrap();
    assert_eq!(addr, from.local_addr().unwrap());
    buf.truncate(n);
    buf
}

#[test]
fn authenticated_ml_dsa_loopback_transfers_only_ciphertext_both_ways() {
    let a = UdpSocket::bind("127.0.0.1:0").unwrap();
    let b = UdpSocket::bind("127.0.0.1:0").unwrap();
    for socket in [&a, &b] {
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
    }
    let host = KeyPair::try_random().unwrap();
    let member = KeyPair::try_random().unwrap();
    assert_eq!(host.private_key().algorithm(), Algorithm::MlDsa);
    let call = room(&host, &member);
    let host_state = roster(&call, 1);
    let member_state = roster(&call, 1);
    let (pending, offer) =
        KaigiMediaOffer::start(host_state.at(10), &host, member.public_key()).unwrap();
    let (mut receiver, answer) = KaigiMediaSession::accept(
        member_state.at(11),
        &member,
        host.public_key(),
        &send(&a, &b, &offer),
    )
    .unwrap();
    let mut sender = pending
        .finish(host_state.at(12), &send(&b, &a, &answer))
        .unwrap();
    let audio = b"confidential voice sample";
    assert_eq!(
        receiver.seal(member_state.at(12), audio),
        Err(KaigiMediaError::AwaitingPublisher)
    );
    let packet = send(&a, &b, &sender.seal(host_state.at(13), audio).unwrap());
    assert!(!packet.windows(audio.len()).any(|window| window == audio));
    assert_eq!(receiver.open(member_state.at(14), &packet).unwrap(), audio);
    assert_eq!(
        receiver.open(member_state.at(15), &packet),
        Err(KaigiMediaError::Replay)
    );
    assert_eq!(
        sender.open(host_state.at(16), &packet),
        Err(KaigiMediaError::Authentication)
    );
    let reply = send(&b, &a, &receiver.seal(member_state.at(17), audio).unwrap());
    assert_ne!(reply, packet);
    assert_eq!(sender.open(host_state.at(18), &reply).unwrap(), audio);
}

#[test]
fn forged_counters_do_not_advance_replay_window_and_frames_are_bounded() {
    let (host, member) = (key(1), key(2));
    let state = roster(&room(&host, &member), 1);
    let view = state.at(10);
    let (mut sender, mut receiver) = connect(view, &host, &member);
    let late = sender.seal(view, b"late").unwrap();
    let current = sender.seal(view, b"next").unwrap();
    let mut altered: MediaFrame = norito::decode_canonical(&current).unwrap();
    altered.sequence = u64::MAX;
    assert_eq!(
        receiver.open(view, &encode(&altered).unwrap()),
        Err(KaigiMediaError::Authentication)
    );
    altered.sequence = 2;
    altered.ciphertext[0] ^= 1;
    assert_eq!(
        receiver.open(view, &encode(&altered).unwrap()),
        Err(KaigiMediaError::Authentication)
    );
    assert_eq!(receiver.open(view, &current).unwrap(), b"next");
    assert_eq!(receiver.open(view, &late), Err(KaigiMediaError::Replay));
    assert_eq!(sender.seal(view, &[]), Err(KaigiMediaError::Frame));
    assert_eq!(
        sender.seal(view, &vec![0; KAIGI_MEDIA_MAX_BYTES + 1]),
        Err(KaigiMediaError::Frame)
    );
    assert_eq!(
        receiver.open(view, &vec![0; MAX_WIRE_BYTES + 1]),
        Err(KaigiMediaError::Frame)
    );
    let payload = vec![7; KAIGI_MEDIA_MAX_BYTES];
    let wire = sender.seal(view, &payload).unwrap();
    assert_eq!(receiver.open(view, &wire).unwrap(), payload);
    assert_eq!(
        receiver.open(state.at(9), &wire),
        Err(KaigiMediaError::Rekey)
    );
    sender.epoch.sent = u64::MAX;
    assert_eq!(sender.seal(view, b"no wrap"), Err(KaigiMediaError::Rekey));
}

#[test]
fn offers_bind_network_call_ordered_signers_epoch_and_fresh_ephemeral_keys() {
    let (host, member, other) = (key(1), key(2), key(3));
    let mut call = room(&host, &member);
    call.participants.push(account(&other));
    call.participants.sort_unstable();
    let state = roster(&call, 1);
    let view = state.at(10);
    let (first, offer) = KaigiMediaOffer::start(view, &host, member.public_key()).unwrap();
    let mut forged = SignedUpdate::decode(&offer).unwrap();
    forged.signature = Signature::try_new(
        other.private_key(),
        &SignedUpdate::certificate(&forged.signing_key, &forged.update).unwrap(),
    )
    .unwrap();
    assert!(
        KaigiMediaSession::accept(view, &member, host.public_key(), &encode(&forged).unwrap())
            .is_err()
    );
    assert!(KaigiMediaSession::accept(view, &other, host.public_key(), &offer).is_err());
    assert!(KaigiMediaSession::accept(view, &member, other.public_key(), &offer).is_err());
    assert!(KaigiMediaOffer::start(view, &host, host.public_key()).is_err());
    let network2 =
        KaigiMediaRoster::from_committed(network(3), &call, NonZeroU64::MIN, |id| Some(id.clone()))
            .unwrap();
    let mut other_room = call.clone();
    other_room.id.call_name = "elsewhere".parse().unwrap();
    for wrong in [network2, roster(&other_room, 1), roster(&call, 2)] {
        assert!(
            KaigiMediaSession::accept(wrong.at(10), &member, host.public_key(), &offer).is_err()
        );
    }
    let (mut receiver, answer) =
        KaigiMediaSession::accept(view, &member, host.public_key(), &offer).unwrap();
    let (second, fresh) = KaigiMediaOffer::start(view, &host, member.public_key()).unwrap();
    assert_ne!(offer, fresh);
    assert!(second.finish(view, &answer).is_err());
    let mut sender = first.finish(view, &answer).unwrap();
    let wire = sender.seal(view, b"single handshake").unwrap();
    let (mut replayed, _) =
        KaigiMediaSession::accept(view, &member, host.public_key(), &offer).unwrap();
    assert_eq!(
        replayed.open(view, &wire),
        Err(KaigiMediaError::Authentication)
    );
    assert_eq!(receiver.open(view, &wire).unwrap(), b"single handshake");
}

#[test]
fn media_roster_requires_single_key_signers() {
    use iroha_data_model::account::{MultisigMember, MultisigPolicy};

    let (host, member) = (key(1), key(2));
    let mut call = room(&host, &member);
    let members = [&member, &key(3)]
        .into_iter()
        .map(|signer| MultisigMember::new(signer.public_key().clone(), 1).unwrap())
        .collect();
    call.participants[0] = AccountId::new_multisig(MultisigPolicy::new(2, members).unwrap());
    assert!(matches!(
        KaigiMediaRoster::from_committed(network(1), &call, NonZeroU64::MIN, |id| Some(id.clone())),
        Err(KaigiMediaError::Membership)
    ));
}

#[test]
fn signer_replacement_ambiguity_and_membership_epochs_revoke_old_keys() {
    let (host, member, successor) = (key(1), key(2), key(3));
    let call = room(&host, &member);
    let old = roster(&call, 1);
    let (mut sender, mut receiver) = connect(old.at(10), &host, &member);
    let prior = sender.seal(old.at(10), b"prior").unwrap();
    for ambiguous in [None, Some(account(&host))] {
        assert!(
            KaigiMediaRoster::from_committed(network(1), &call, NonZeroU64::MIN, |_| ambiguous
                .clone())
            .is_err()
        );
    }
    let rotated = KaigiMediaRoster::from_committed(network(1), &call, NonZeroU64::MIN, |id| {
        Some(if *id == account(&member) {
            account(&successor)
        } else {
            id.clone()
        })
    })
    .unwrap();
    assert_eq!(
        receiver.open(rotated.at(11), &prior),
        Err(KaigiMediaError::Rekey)
    );
    assert_eq!(
        receiver.open(old.at(10), &prior),
        Err(KaigiMediaError::Rekey)
    );
    assert!(KaigiMediaOffer::start(rotated.at(11), &host, member.public_key()).is_err());
    assert_eq!(
        sender.seal(roster(&call, 2).at(12), b"new epoch"),
        Err(KaigiMediaError::Rekey)
    );
    let (mut fresh, mut target) = connect(rotated.at(12), &host, &successor);
    assert_eq!(
        target.open(rotated.at(12), &prior),
        Err(KaigiMediaError::Authentication)
    );
    let wire = fresh.seal(rotated.at(12), b"successor").unwrap();
    assert_eq!(target.open(rotated.at(12), &wire).unwrap(), b"successor");
    fresh.revoke();
    assert_eq!(
        fresh.seal(rotated.at(13), b"stale"),
        Err(KaigiMediaError::Rekey)
    );
}

#[test]
fn private_departure_excludes_old_participant_and_requires_fresh_handshake() {
    let (host, member) = (key(1), key(2));
    let mut call = room(&host, &member);
    let scalar = |n| KaigiAuthorizationScalarV1::from_le_bytes([n; 32]).unwrap();
    call.privacy_mode = KaigiPrivacyMode::ZkRosterV1;
    call.participants.clear();
    call.host_commitment = Some(KaigiParticipantCommitment {
        commitment: scalar(1),
    });
    call.nullifier_log
        .push(KaigiParticipantNullifier { digest: scalar(3) });
    let commitment = KaigiParticipantCommitment {
        commitment: scalar(2),
    };
    call.push_commitment(commitment);
    assert!(
        KaigiMediaRoster::from_committed(network(1), &call, NonZeroU64::MIN, |id| Some(id.clone()))
            .is_err()
    );
    call.private_participation
        .commit_join(&account(&member), 1, commitment.commitment)
        .unwrap();
    let active = roster(&call, 1);
    let (mut sender, mut receiver) = connect(active.at(10), &host, &member);
    let packet = sender.seal(active.at(10), b"before leave").unwrap();
    call.private_participation
        .commit_leave(&account(&member), 1, commitment.commitment)
        .unwrap();
    assert!(call.remove_commitment(&commitment));
    let departed = roster(&call, 2);
    assert!(KaigiMediaOffer::start(departed.at(11), &host, member.public_key()).is_err());
    assert_eq!(
        sender.seal(departed.at(11), b"after leave"),
        Err(KaigiMediaError::Rekey)
    );
    assert_eq!(
        receiver.open(departed.at(11), &packet),
        Err(KaigiMediaError::Rekey)
    );
    call.private_participation
        .commit_join(&account(&member), 2, scalar(4))
        .unwrap();
    call.push_commitment(KaigiParticipantCommitment {
        commitment: scalar(4),
    });
    let rejoined = roster(&call, 3);
    let (mut fresh, mut target) = connect(rejoined.at(12), &host, &member);
    assert_eq!(
        target.open(rejoined.at(12), &packet),
        Err(KaigiMediaError::Authentication)
    );
    let new = fresh.seal(rejoined.at(12), b"after rejoin").unwrap();
    assert_eq!(target.open(rejoined.at(12), &new).unwrap(), b"after rejoin");
}

#[test]
fn ended_or_expired_views_stop_pending_and_live_sessions_irrevocably() {
    let (host, member) = (key(1), key(2));
    let mut call = room(&host, &member);
    let state = roster(&call, 1);
    let expiry = call.expires_at_ms();
    assert!(KaigiMediaOffer::start(state.at(9), &host, member.public_key()).is_err());
    call.status = KaigiStatus::Ended;
    call.ended_at_ms = Some(20);
    let ended = roster(&call, 1);
    for closed in [ended.at(20), state.at(expiry)] {
        assert!(KaigiMediaOffer::start(closed, &host, member.public_key()).is_err());
        let (pending, offer) =
            KaigiMediaOffer::start(state.at(10), &host, member.public_key()).unwrap();
        let (mut receiver, answer) =
            KaigiMediaSession::accept(state.at(10), &member, host.public_key(), &offer).unwrap();
        assert!(pending.finish(closed, &answer).is_err());
        assert_eq!(
            receiver.seal(closed, b"closed"),
            Err(KaigiMediaError::Inactive)
        );
        assert_eq!(
            receiver.seal(state.at(10), b"rollback"),
            Err(KaigiMediaError::Rekey)
        );
    }
}

#[test]
fn media_rekeys_at_the_streaming_payload_and_time_budgets() {
    let (host, member) = (key(1), key(2));
    let state = roster(&room(&host, &member), 1);
    let start = state.at(10);
    let (mut tx, mut rx) = connect(start, &host, &member);
    tx.epoch
        .cadence
        .set_total_payload_bytes(SessionCadence::PAYLOAD_BUDGET_BYTES - 1);
    rx.epoch
        .cadence
        .set_total_payload_bytes(SessionCadence::PAYLOAD_BUDGET_BYTES);
    let wire = tx.seal(start, b"x").unwrap();
    assert_eq!(rx.open(start, &wire), Err(KaigiMediaError::Rekey));
    assert_eq!(tx.seal(start, b"y"), Err(KaigiMediaError::Rekey));
    let (mut tx, _) = connect(start, &host, &member);
    let deadline = 10 + SessionCadence::DURATION_BUDGET_MS;
    tx.seal(state.at(deadline), b"ok").unwrap();
    assert_eq!(
        tx.seal(state.at(deadline + 1), b"late"),
        Err(KaigiMediaError::Rekey)
    );
    let (mut tx, _) = connect(start, &host, &member);
    tx.epoch.started -= Duration::from_millis(SessionCadence::DURATION_BUDGET_MS + 1);
    assert_eq!(tx.seal(start, b"quiet chain"), Err(KaigiMediaError::Rekey));
}
