//! Kaigi pairwise transport and trusted membership transition tests.

use std::{collections::BTreeMap, net::UdpSocket, time::Duration};

use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    account::{MultisigMember, MultisigPolicy},
    kaigi::{
        KaigiParticipantCommitment, KaigiRoomPolicy,
        scalar::KaigiAuthorizationScalarV1,
        session::{KAIGI_ROSTER_PAGE_SEATS_V1, KaigiLiveSeatV1, kaigi_instance_v1},
    },
};
use iroha_model_base::domain::DomainId;

use super::*;

pub(super) const CREATED: u64 = 10;

pub(super) fn network(n: u8) -> NetworkId {
    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([n; 32])))
}

pub(super) fn key(seed: u8) -> KeyPair {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap()
}

pub(super) fn account(key: &KeyPair) -> AccountId {
    AccountId::new(key.public_key().clone())
}

/// A seat whose owner is the account of its own media key.
pub(super) fn identity(key: &KeyPair) -> KaigiMediaIdentity {
    KaigiMediaIdentity::new(account(key), key.clone())
}

pub(super) fn scalar(n: u64) -> KaigiAuthorizationScalarV1 {
    let mut bytes = [0; 32];
    bytes[..8].copy_from_slice(&n.to_le_bytes());
    KaigiAuthorizationScalarV1::from_le_bytes(bytes).unwrap()
}

/// The rows of one call, changed the way the ledger changes them.
#[derive(Clone)]
pub(super) struct Room {
    pub(super) network: NetworkId,
    pub(super) call: KaigiCallV1,
    pub(super) pages: BTreeMap<u16, KaigiRosterPageV1>,
}

impl Room {
    fn epoch(&mut self) -> u64 {
        self.call.epoch += 1;
        self.call.epoch
    }

    pub(super) fn join(&mut self, owner: AccountId, media_key: Option<&PublicKey>) {
        let epoch = self.epoch();
        let index = self
            .call
            .pages
            .iter()
            .position(|seats| usize::from(*seats) < KAIGI_ROSTER_PAGE_SEATS_V1)
            .unwrap_or(self.call.pages.len());
        let page = self.pages.entry(u16::try_from(index).unwrap()).or_default();
        page.insert(KaigiLiveSeatV1 {
            owner,
            media_key: media_key.map(KaigiMediaKeyIdV1::new),
            commitment: (self.call.privacy_mode == KaigiPrivacyMode::ZkRosterV1)
                .then(|| scalar(1_000 + epoch)),
            sequence: 1,
            epoch,
        })
        .unwrap();
        if index == self.call.pages.len() {
            self.call.pages.push(0);
        }
        self.call.pages[index] += 1;
        self.call.retained_seats += 1;
    }

    pub(super) fn leave(&mut self, owner: &AccountId) {
        self.epoch();
        let number = *self
            .pages
            .iter()
            .find(|(_, page)| page.seat(owner).is_some())
            .expect("the member is in the call")
            .0;
        let page = self.pages.get_mut(&number).unwrap();
        page.remove(owner).unwrap();
        if page.seats.is_empty() {
            self.pages.remove(&number);
        }
        self.call.pages[usize::from(number)] -= 1;
        while self.call.pages.last() == Some(&0) {
            self.call.pages.pop();
        }
    }

    pub(super) fn set_key(&mut self, owner: &AccountId, media_key: Option<&PublicKey>) {
        let epoch = self.epoch();
        let media_key = media_key.map(KaigiMediaKeyIdV1::new);
        if *owner == self.call.host {
            self.call.host_media_key = media_key;
            return;
        }
        let seat = self
            .pages
            .values_mut()
            .find_map(|page| page.seat_mut(owner))
            .expect("the member is in the call");
        seat.media_key = media_key;
        seat.epoch = epoch;
    }

    /// The same rows under another network or call name.
    pub(super) fn moved(&self, network: NetworkId, id: KaigiId) -> Self {
        self.created(network, id, CREATED)
    }

    /// The same rows of a call that began at another ledger time.
    pub(super) fn created(&self, network: NetworkId, id: KaigiId, created_at_ms: u64) -> Self {
        let mut moved = self.clone();
        moved.network = network;
        moved.call.id = id;
        moved.call.created_at_ms = created_at_ms;
        moved.call.instance =
            kaigi_instance_v1(&network, &moved.call.id, &moved.call.host, created_at_ms);
        moved
    }

    pub(super) fn try_roster(&self) -> Result<KaigiMediaRoster> {
        KaigiMediaRoster::from_call(&self.network, &self.call, &self.pages)
    }

    pub(super) fn roster(&self) -> KaigiMediaRoster {
        self.try_roster().unwrap()
    }
}

pub(super) fn call_id(name: &str) -> KaigiId {
    KaigiId::new(
        DomainId::try_new("kaigi", "universal").unwrap(),
        name.parse().unwrap(),
    )
}

pub(super) fn empty_room(host: &KeyPair, privacy_mode: KaigiPrivacyMode) -> Room {
    let (network, id) = (network(1), call_id("meeting"));
    let owner = account(host);
    let private = privacy_mode == KaigiPrivacyMode::ZkRosterV1;
    Room {
        network,
        call: KaigiCallV1 {
            instance: kaigi_instance_v1(&network, &id, &owner, CREATED),
            id,
            host: owner,
            host_media_key: Some(KaigiMediaKeyIdV1::new(host.public_key())),
            host_commitment: private.then(|| KaigiParticipantCommitment {
                commitment: scalar(1),
            }),
            title: None,
            description: None,
            metadata: Default::default(),
            scheduled_start_ms: None,
            max_participants: 4_096,
            gas_rate_per_minute: 0,
            privacy_mode,
            room_policy: KaigiRoomPolicy::Authenticated,
            relay_route: None,
            status: KaigiStatus::Active,
            created_at_ms: CREATED,
            ended_at_ms: None,
            epoch: 0,
            pages: Vec::new(),
            retained_seats: 0,
            total_duration_ms: 0,
            total_billed_gas: 0,
            segments_recorded: 0,
            tariff: None,
            next_deposit: 0,
            open_deposits: 0,
        },
        pages: BTreeMap::new(),
    }
}

pub(super) fn room(host: &KeyPair, members: &[&KeyPair]) -> Room {
    let mut room = empty_room(host, KaigiPrivacyMode::Transparent);
    for member in members {
        room.join(account(member), Some(member.public_key()));
    }
    room
}

pub(super) fn connect(
    view: KaigiMediaView<'_>,
    host: &KeyPair,
    member: &KeyPair,
) -> (KaigiMediaSession, KaigiMediaSession) {
    let (host, member) = (identity(host), identity(member));
    let (pending, offer) = KaigiMediaOffer::start(view, &host, member.owner()).unwrap();
    let (receiver, answer) =
        KaigiMediaSession::accept(view, &member, host.owner(), &offer).unwrap();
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
    let room = room(&host, &[&member]);
    let host_state = room.roster();
    let member_state = room.roster();
    let (host, member) = (identity(&host), identity(&member));
    let (pending, offer) =
        KaigiMediaOffer::start(host_state.at(10), &host, member.owner()).unwrap();
    assert_eq!(pending.peer(), member.owner());
    let (mut receiver, answer) = KaigiMediaSession::accept(
        member_state.at(11),
        &member,
        host.owner(),
        &send(&a, &b, &offer),
    )
    .unwrap();
    let mut sender = pending
        .finish(host_state.at(12), &send(&b, &a, &answer))
        .unwrap();
    assert_eq!(sender.peer(), member.owner());
    assert_eq!(receiver.peer(), host.owner());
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
    let state = room(&host, &[&member]).roster();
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
    let room = room(&host, &[&member, &other]);
    let state = room.roster();
    let view = state.at(10);
    let (host, member, other) = (identity(&host), identity(&member), identity(&other));
    let (first, offer) = KaigiMediaOffer::start(view, &host, member.owner()).unwrap();
    let mut forged = SignedUpdate::decode(&offer).unwrap();
    let theirs = other
        .seal(&SignedUpdate::certificate(&forged.signing_key, &forged.update).unwrap())
        .unwrap();
    forged.seal.signature.clone_from(&theirs.signature);
    assert!(
        KaigiMediaSession::accept(view, &member, host.owner(), &encode(&forged).unwrap()).is_err()
    );
    // Presenting the key that made the signature does not help either.
    forged.seal = theirs;
    assert!(
        KaigiMediaSession::accept(view, &member, host.owner(), &encode(&forged).unwrap()).is_err()
    );
    assert!(KaigiMediaSession::accept(view, &other, host.owner(), &offer).is_err());
    assert!(KaigiMediaSession::accept(view, &member, other.owner(), &offer).is_err());
    assert!(KaigiMediaOffer::start(view, &host, host.owner()).is_err());
    let mut later = room.clone();
    later.call.epoch += 1;
    for wrong in [
        room.moved(network(3), room.call.id.clone()),
        room.moved(room.network, call_id("elsewhere")),
        later,
    ] {
        assert!(
            KaigiMediaSession::accept(wrong.roster().at(10), &member, host.owner(), &offer)
                .is_err()
        );
    }
    let (mut receiver, answer) =
        KaigiMediaSession::accept(view, &member, host.owner(), &offer).unwrap();
    let (second, fresh) = KaigiMediaOffer::start(view, &host, member.owner()).unwrap();
    assert_ne!(offer, fresh);
    assert!(second.finish(view, &answer).is_err());
    let mut sender = first.finish(view, &answer).unwrap();
    let wire = sender.seal(view, b"single handshake").unwrap();
    let (mut replayed, _) = KaigiMediaSession::accept(view, &member, host.owner(), &offer).unwrap();
    assert_eq!(
        replayed.open(view, &wire),
        Err(KaigiMediaError::Authentication)
    );
    assert_eq!(receiver.open(view, &wire).unwrap(), b"single handshake");
}

#[test]
fn both_hybrid_contributions_and_one_use_proofs_are_authenticated() {
    let (host, member) = (key(1), key(2));
    let roster = room(&host, &[&member]).roster();
    let view = roster.at(10);
    let (host, member) = (identity(&host), identity(&member));
    for part in 0..5 {
        let (pending, offer) = KaigiMediaOffer::start(view, &host, member.owner()).unwrap();
        let (_, answer) = KaigiMediaSession::accept(view, &member, host.owner(), &offer).unwrap();
        let change = |wire: &[u8], is_answer: bool| {
            let mut changed = SignedUpdate::decode(wire).unwrap();
            assert_eq!(changed.update.answer, is_answer);
            assert_eq!(
                changed.update.ml_kem.len(),
                if is_answer { 1088 } else { 1184 }
            );
            match part {
                0 => changed.update.x25519[0] ^= 1,
                1 => changed.update.ml_kem[0] ^= 1,
                2 => changed.update.ml_kem.clear(),
                3 => changed.update.answer = !is_answer,
                // A well-formed proof from the other direction reaches authentication.
                // Empty or all-zero signatures would fail during Norito decoding.
                _ => {
                    changed.proof = SignedUpdate::decode(if is_answer { &offer } else { &answer })
                        .unwrap()
                        .proof;
                }
            }
            encode(&changed).unwrap()
        };
        assert!(matches!(
            KaigiMediaSession::accept(view, &member, host.owner(), &change(&offer, false)),
            Err(KaigiMediaError::Authentication)
        ));
        assert!(matches!(
            pending.finish(view, &change(&answer, true)),
            Err(KaigiMediaError::Authentication)
        ));
    }
}

#[test]
fn a_signed_classical_only_offer_or_answer_is_refused() {
    let (host, member) = (key(1), key(2));
    let roster = room(&host, &[&member]).roster();
    let view = roster.at(10);
    let (host, member) = (identity(&host), identity(&member));
    let (pending, wire) = KaigiMediaOffer::start(view, &host, member.owner()).unwrap();
    let mut update = SignedUpdate::decode(&wire).unwrap().update;
    let pair = view.pair(host.owner(), member.owner()).unwrap();
    update.ml_kem.clear();
    update.offer_id = commit(b"hybrid-offer", &[&pair, &update.x25519, &update.ml_kem]).unwrap();
    let (offer, _) = SignedUpdate::issue(&host, update).unwrap();
    assert!(matches!(
        KaigiMediaSession::accept(view, &member, host.owner(), &encode(&offer).unwrap()),
        Err(KaigiMediaError::Authentication)
    ));
    let (_, wire) = KaigiMediaSession::accept(view, &member, host.owner(), &wire).unwrap();
    let mut update = SignedUpdate::decode(&wire).unwrap().update;
    update.ml_kem.clear();
    let (answer, _) = SignedUpdate::issue(&member, update).unwrap();
    assert!(matches!(
        pending.finish(view, &encode(&answer).unwrap()),
        Err(KaigiMediaError::Authentication)
    ));
}

#[test]
fn rekeyed_and_multisig_owners_take_part_through_their_media_key() {
    let (host, media) = (key(1), key(9));
    let members = [key(2), key(3)]
        .iter()
        .map(|signer| MultisigMember::new(signer.public_key().clone(), 1).unwrap())
        .collect();
    let owner = AccountId::new_multisig(MultisigPolicy::new(2, members).unwrap());
    let mut room = room(&host, &[]);
    room.join(owner.clone(), Some(media.public_key()));
    let state = room.roster();
    let view = state.at(10);
    let (host, member) = (
        identity(&host),
        KaigiMediaIdentity::new(owner.clone(), media),
    );
    let (pending, offer) = KaigiMediaOffer::start(view, &host, &owner).unwrap();
    let (mut rx, answer) = KaigiMediaSession::accept(view, &member, host.owner(), &offer).unwrap();
    let mut tx = pending.finish(view, &answer).unwrap();
    let wire = tx.seal(view, b"no account key online").unwrap();
    assert_eq!(rx.open(view, &wire).unwrap(), b"no account key online");
    let install = member.install(room.call.id.clone());
    assert_eq!(
        install.media_key,
        Some(KaigiMediaKeyIdV1::new(member.media_key()))
    );
}

#[test]
fn a_member_who_names_anothers_key_speaks_for_nobody_and_stops_nobody() {
    let (host, alice, mallory) = (key(1), key(2), key(3));
    let mut room = room(&host, &[&alice]);
    let copycat = account(&mallory);
    room.join(copycat.clone(), Some(alice.public_key()));
    let state = room.roster();
    let view = state.at(10);
    assert_eq!(view.parties().count(), 3);
    let (host_id, alice_id) = (identity(&host), identity(&alice));
    // Alice answers for her own seat only, also when the offer reaches her.
    let (_, offer) = KaigiMediaOffer::start(view, &host_id, &copycat).unwrap();
    assert!(KaigiMediaSession::accept(view, &alice_id, host_id.owner(), &offer).is_err());
    // What Alice signs cannot be passed off as the copycat's.
    let (_, offer) = KaigiMediaOffer::start(view, &alice_id, host_id.owner()).unwrap();
    assert!(KaigiMediaSession::accept(view, &host_id, &copycat, &offer).is_err());
    let own = KaigiMediaIdentity::new(copycat, mallory);
    assert!(matches!(
        KaigiMediaOffer::start(view, &own, host_id.owner()),
        Err(KaigiMediaError::MediaKey)
    ));
    let (mut tx, mut rx) = connect(view, &host, &alice);
    let wire = tx.seal(view, b"undisturbed").unwrap();
    assert_eq!(rx.open(view, &wire).unwrap(), b"undisturbed");
}

#[test]
fn a_seat_without_a_media_key_is_present_but_silent() {
    let (host, member) = (key(1), key(2));
    let mut room = room(&host, &[]);
    room.join(account(&member), None);
    let state = room.roster();
    let view = state.at(10);
    assert_eq!(view.members().len(), 2);
    assert_eq!(view.parties().collect::<Vec<_>>(), [&account(&host)]);
    assert!(matches!(
        KaigiMediaOffer::start(view, &identity(&host), &account(&member)),
        Err(KaigiMediaError::MediaKey)
    ));
    assert!(matches!(
        KaigiMediaOffer::start(view, &identity(&member), &account(&host)),
        Err(KaigiMediaError::MediaKey)
    ));
    assert!(matches!(
        KaigiMediaOffer::start(view, &identity(&host), &account(&key(3))),
        Err(KaigiMediaError::Membership)
    ));
    // The host has no special place in media.
    room.set_key(&account(&member), Some(member.public_key()));
    room.set_key(&account(&host), None);
    let state = room.roster();
    assert_eq!(state.at(10).host(), &account(&host));
    assert_eq!(
        state.at(10).parties().collect::<Vec<_>>(),
        [&account(&member)]
    );
}

#[test]
fn an_incomplete_or_contradictory_roster_is_no_roster() {
    let mut room = room(&key(1), &[&key(2), &key(3)]);
    let refused = |room: &Room| matches!(room.try_roster(), Err(KaigiMediaError::Membership));
    let mut missing = room.clone();
    missing.pages.clear();
    assert!(refused(&missing));
    let mut short = room.clone();
    short.pages.get_mut(&0).unwrap().seats.pop();
    assert!(refused(&short));
    let mut unlisted = room.clone();
    unlisted.pages.insert(1, room.pages[&0].clone());
    assert!(refused(&unlisted));
    // The header can count a second page, but an owner has one seat.
    let mut twice = unlisted;
    twice.call.pages.push(2);
    twice.call.retained_seats += 2;
    assert!(refused(&twice));
    let mut foreign = room.clone();
    foreign.network = network(2);
    assert!(refused(&foreign));
    room.call.epoch = 0;
    assert!(refused(&room));
}

#[test]
fn a_changed_media_key_and_every_membership_epoch_revoke_old_keys() {
    let (host, member, successor) = (key(1), key(2), key(3));
    let mut room = room(&host, &[&member]);
    let old = room.roster();
    let (mut sender, mut receiver) = connect(old.at(10), &host, &member);
    let (mut unchanged, _) = connect(old.at(10), &host, &member);
    let prior = sender.seal(old.at(10), b"prior").unwrap();
    room.set_key(&account(&member), Some(successor.public_key()));
    let rotated = room.roster();
    assert_eq!(
        receiver.open(rotated.at(11), &prior),
        Err(KaigiMediaError::Rekey)
    );
    assert_eq!(
        receiver.open(old.at(10), &prior),
        Err(KaigiMediaError::Rekey)
    );
    // The seat stays the member's, but its old key no longer speaks for it.
    assert!(matches!(
        KaigiMediaOffer::start(rotated.at(11), &identity(&member), &account(&host)),
        Err(KaigiMediaError::MediaKey)
    ));
    let mut same_people = room.clone();
    same_people.call.epoch += 1;
    assert_eq!(
        unchanged.seal(same_people.roster().at(12), b"new epoch"),
        Err(KaigiMediaError::Rekey)
    );
    let current = KaigiMediaIdentity::new(account(&member), successor);
    let view = rotated.at(12);
    let (pending, offer) = KaigiMediaOffer::start(view, &identity(&host), current.owner()).unwrap();
    let (mut target, answer) =
        KaigiMediaSession::accept(view, &current, &account(&host), &offer).unwrap();
    let mut fresh = pending.finish(view, &answer).unwrap();
    assert_eq!(
        target.open(view, &prior),
        Err(KaigiMediaError::Authentication)
    );
    let wire = fresh.seal(view, b"successor").unwrap();
    assert_eq!(target.open(view, &wire).unwrap(), b"successor");
    fresh.revoke();
    assert_eq!(
        fresh.seal(rotated.at(13), b"stale"),
        Err(KaigiMediaError::Rekey)
    );
}

#[test]
fn departure_excludes_old_participant_and_requires_fresh_handshake_in_both_modes() {
    for mode in [KaigiPrivacyMode::Transparent, KaigiPrivacyMode::ZkRosterV1] {
        let (host, member) = (key(1), key(2));
        let mut room = empty_room(&host, mode);
        room.join(account(&member), Some(member.public_key()));
        let mut unproven = room.clone();
        let seat = &mut unproven.pages.get_mut(&0).unwrap().seats[0];
        seat.commitment = seat.commitment.is_none().then(|| scalar(2));
        assert!(unproven.try_roster().is_err());
        let active = room.roster();
        let (mut sender, mut receiver) = connect(active.at(10), &host, &member);
        let packet = sender.seal(active.at(10), b"before leave").unwrap();
        room.leave(&account(&member));
        let departed = room.roster();
        assert!(
            KaigiMediaOffer::start(departed.at(11), &identity(&host), &account(&member)).is_err()
        );
        assert_eq!(
            sender.seal(departed.at(11), b"after leave"),
            Err(KaigiMediaError::Rekey)
        );
        assert_eq!(
            receiver.open(departed.at(11), &packet),
            Err(KaigiMediaError::Rekey)
        );
        room.join(account(&member), Some(member.public_key()));
        let rejoined = room.roster();
        let (mut fresh, mut target) = connect(rejoined.at(12), &host, &member);
        assert_eq!(
            target.open(rejoined.at(12), &packet),
            Err(KaigiMediaError::Authentication)
        );
        let new = fresh.seal(rejoined.at(12), b"after rejoin").unwrap();
        assert_eq!(target.open(rejoined.at(12), &new).unwrap(), b"after rejoin");
    }
}

#[test]
fn ended_or_expired_views_stop_pending_and_live_sessions_irrevocably() {
    let (host, member) = (key(1), key(2));
    let mut room = room(&host, &[&member]);
    let state = room.roster();
    let expiry = room.call.expires_at_ms();
    let (host_id, member_id) = (identity(&host), identity(&member));
    assert!(KaigiMediaOffer::start(state.at(9), &host_id, member_id.owner()).is_err());
    room.leave(member_id.owner());
    room.call.status = KaigiStatus::Ended;
    room.call.ended_at_ms = Some(20);
    let ended = room.roster();
    for closed in [ended.at(20), state.at(expiry)] {
        assert!(KaigiMediaOffer::start(closed, &host_id, member_id.owner()).is_err());
        let (pending, offer) =
            KaigiMediaOffer::start(state.at(10), &host_id, member_id.owner()).unwrap();
        let (mut receiver, answer) =
            KaigiMediaSession::accept(state.at(10), &member_id, host_id.owner(), &offer).unwrap();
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
    let state = room(&host, &[&member]).roster();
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

#[test]
fn generated_identities_are_fresh_and_install_their_own_key() {
    let owner = account(&key(1));
    let (a, b) = (
        KaigiMediaIdentity::generate(owner.clone()).unwrap(),
        KaigiMediaIdentity::generate(owner.clone()).unwrap(),
    );
    assert_eq!(a.owner(), &owner);
    assert_ne!(a.media_key(), b.media_key());
    assert_ne!(a.media_key(), key(1).public_key());
    assert_eq!(
        a.install(call_id("meeting")),
        SetKaigiMediaKeyV1::install(call_id("meeting"), a.media_key())
    );
}
