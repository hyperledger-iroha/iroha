//! The same bounded request, response and durable participant paths as the daemon.
use super::*;
use iroha_data_model::sumeragi_finality::{
    pq_beacon::fixture, test_fixtures::NativeFinalityFixture,
};

struct Operator {
    key: KeyPair,
    session: Session,
    inbox: Inbox,
    home: PrivateDirectory,
}

impl Operator {
    fn start(dir: &std::path::Path, round: &RoundV1, key: &KeyPair, sign: bool) -> Self {
        let fresh = !dir.join("custody").exists();
        let home = PrivateDirectory::open_or_create(dir.join("custody")).unwrap();
        if fresh {
            provision(&home).unwrap();
        }
        let inbox = Inbox::new(
            PrivateDirectory::open_or_create(dir.join("inbox")).unwrap(),
            PrivateDirectory::open_or_create(dir.join("archive")).unwrap(),
            false,
        );
        let mut session = Session::new(round.clone(), key);
        if sign {
            session.participant =
                Some(Participant::open(&home, round, key, session.me.unwrap()).unwrap());
        }
        Self {
            key: key.clone(),
            session,
            inbox,
            home,
        }
    }
}

fn roundtrip(packet: Packet) -> Packet {
    Packet::decode(&packet.encode().unwrap()).unwrap()
}

fn exchange(ops: &mut [Operator], kind: u8) {
    for i in 0..ops.len() {
        for j in (0..ops.len()).rev() {
            if i == j {
                continue;
            }
            let request = roundtrip(Packet::request(&ops[i].session.round, kind, 0));
            if !ops[i].session.needs(j as u8, kind) {
                continue;
            }
            let mut request = request;
            loop {
                let response = roundtrip(
                    ops[j]
                        .session
                        .serve(Some(i as u8), &request)
                        .expect("available object"),
                );
                let more =
                    (response.offset as usize + response.body.len()) < response.total as usize;
                let dest = &mut ops[i];
                let accepted =
                    dest.session
                        .receive(&dest.inbox, &dest.key, j as u8, response, true);
                if !more {
                    assert_eq!(accepted, Some(()), "failed {kind} from {j} to {i}");
                    break;
                }
                let offset = dest.session.parts[&(j as u8, kind)].offset();
                request = roundtrip(Packet::request(&dest.session.round, kind, offset));
            }
        }
    }
}

#[test]
fn encrypted_peer_delivery_retries_after_crash_and_opens_only_after_qc() {
    let mut chain = NativeFinalityFixture::start_pq_beacon("live-pq-recovery");
    let round = chain.pq_beacon_round();
    let keys = fixture::validators();
    let root = tempfile::tempdir().unwrap();
    let path = |i: usize| root.path().join(format!("op-{i}"));
    for i in 0..3 {
        std::fs::create_dir(path(i)).unwrap();
    }
    let mut ops = (0..3)
        .map(|i| Operator::start(&path(i), &round, &keys[i], true))
        .collect::<Vec<_>>();
    // One of four incumbents remains entirely offline. A different peer cannot
    // redirect a signed registration or read somebody else's envelope.
    let reg = ops[0]
        .session
        .serve(Some(1), &Packet::request(&round, REG, 0))
        .unwrap();
    let second = &mut ops[1];
    assert!(
        second
            .session
            .receive(&second.inbox, &second.key, 2, roundtrip(reg), true)
            .is_none()
    );
    exchange(&mut ops, REG);
    let delivery = |op: &Operator| {
        op.session
            .serve(Some(1), &Packet::request(&round, DELIVERY, 0))
            .unwrap()
    };
    let original = delivery(&ops[0]).body;
    let mut damaged = delivery(&ops[0]);
    *damaged.body.last_mut().unwrap() ^= 1;
    let second = &mut ops[1];
    assert!(
        second
            .session
            .receive(&second.inbox, &second.key, 0, roundtrip(damaged), true)
            .is_none()
    );
    assert!(
        second
            .session
            .serve(Some(0), &Packet::request(&round, RECEIPT, 0))
            .is_none()
    );
    ops[0] = Operator::start(&path(0), &round, &keys[0], true);
    exchange(&mut ops, REG);
    assert_eq!(original, delivery(&ops[0]).body);
    exchange(&mut ops, DELIVERY);
    let mut forged = ops[0]
        .session
        .serve(Some(1), &Packet::request(&round, RECEIPT, 0))
        .unwrap();
    *forged.body.last_mut().unwrap() ^= 1;
    let second = &mut ops[1];
    assert!(
        second
            .session
            .receive(&second.inbox, &second.key, 0, roundtrip(forged), true)
            .is_none()
    );
    exchange(&mut ops, RECEIPT);
    exchange(&mut ops, DEAL);
    for op in &mut ops {
        op.session.prepare(&op.inbox).unwrap();
        assert!(op.session.proposal.is_some());
        assert!(
            op.session
                .serve(Some(1), &Packet::request(&round, ROWS, 0))
                .is_none()
        );
        assert!(
            op.session
                .serve(None, &Packet::request(&round, DELIVERY, 0))
                .is_none()
        );
    }
    exchange(&mut ops, FREEZE);

    let bytes = ops[0].session.proposal.clone().unwrap();
    let marker = round.freeze_marker(&bytes).unwrap();
    let control = ControlWitness::try_from_slice(&marker).unwrap();
    let mut lookup = Packet::request(&round, FREEZE, 0);
    lookup.body = control.as_slice().to_vec();
    let relay = &mut ops[2];
    relay.session.proposal = None;
    // A joining observer lacks a seat in this incumbent committee. It can
    // still recover the leader's exact public table from a different peer.
    let mut reads = 0;
    let lookup = roundtrip(lookup);
    let response = relay
        .session
        .answer(&relay.inbox, None, &lookup, &mut reads)
        .unwrap();
    assert_eq!(response.body, bytes);
    assert_eq!(reads, 1);
    assert!(
        relay
            .session
            .answer(
                &relay.inbox,
                None,
                &Packet::request(&round, DELIVERY, 0),
                &mut reads
            )
            .is_none()
    );
    let mut wrong = Packet::request(&round, FREEZE, 0);
    wrong.body = vec![0; 48];
    assert!(
        relay
            .session
            .answer(&relay.inbox, None, &wrong, &mut reads)
            .is_none()
    );
    reads = 4;
    assert!(
        relay
            .session
            .answer(&relay.inbox, None, &lookup, &mut reads)
            .is_none()
    );
    assert!(relay.session.proposal.is_none());
    assert!(relay.session.rows.is_none());
    let mut reader = chain.verifier();
    let block = chain.block_with_submitted_work(chain.next_header());
    let certified = chain.certify_beacon_freeze(block, &marker);
    let parent = reader.verify(&certified).unwrap();
    // A recipient restoring its custody no longer needs its independent
    // dealer key. Losing that key must still prevent a fresh draw.
    let key_dir = ops[0].home.open_child("keys").unwrap();
    key_dir
        .remove_private(format!("dealer-{}-00.mlkem", hex::encode(round.slot())))
        .unwrap();
    assert!(Participant::open(&ops[0].home, &round, &keys[0], 0).is_err());
    drop(key_dir);
    // Everyone restarts between the freeze QC and the first release.
    drop(ops);
    let mut ops = (0..3)
        .map(|i| Operator::start(&path(i), &round, &keys[i], false))
        .collect::<Vec<_>>();
    for op in &mut ops {
        assert!(
            op.session
                .authorize(
                    &op.inbox,
                    &op.home,
                    &op.key,
                    &parent,
                    &ControlWitness::empty()
                )
                .is_err()
        );
        assert!(op.session.rows.is_none());
        op.session
            .authorize(&op.inbox, &op.home, &op.key, &parent, &control)
            .unwrap();
        assert!(op.session.rows.is_some());
        op.session.finish(&op.inbox).unwrap();
        assert!(op.session.opening.is_none());
    }
    ops.pop();
    exchange(&mut ops, ROWS);
    let mut draw = None;
    for op in &mut ops {
        op.session.finish(&op.inbox).unwrap();
        let opening = op.session.opening.as_ref().unwrap();
        let outcome = round
            .freeze(&parent, &bytes)
            .unwrap()
            .verify_opening(opening)
            .unwrap();
        assert_eq!(*draw.get_or_insert(outcome), outcome);
    }
    // A missing original key cannot result in registration of a new identity.
    let keys_home = ops[1].home.open_child("keys").unwrap();
    keys_home
        .remove_private(format!("recipient-{}-01.mlkem", hex::encode(round.slot())))
        .unwrap();
    assert!(Participant::open(&ops[1].home, &round, &keys[1], 1).is_err());
}

#[test]
fn busy_custody_retries_only_missing_rows_and_peers_keep_partial_responses_pending() {
    let mut chain = NativeFinalityFixture::start_pq_beacon("live-row-retry");
    let round = chain.pq_beacon_round();
    let committee = Committee::prepare(round.clone(), &fixture::validators());
    let control = committee.proposal.control();
    let marker = round.freeze_marker(committee.proposal.evidence()).unwrap();
    let mut reader = chain.verifier();
    let block = chain.block_with_submitted_work(chain.next_header());
    let certified = chain.certify_beacon_freeze(block, &marker);
    let parent = reader.verify(&certified).unwrap();
    let frozen = round
        .freeze(&parent, committee.proposal.evidence())
        .unwrap();
    let (seat, dealers) = (0..round.keys().len() as u8)
        .map(|seat| {
            let dealers = frozen
                .deals()
                .iter()
                .filter(|deal| deal.receipts.iter().any(|receipt| receipt.seat == seat))
                .map(|deal| deal.commitment.dealer)
                .collect::<Vec<_>>();
            (seat, dealers)
        })
        .find(|(_, dealers)| dealers.len() >= 2)
        .unwrap();
    let start = |seat: u8| {
        Operator::start(
            &committee.root.path().join(seat.to_string()),
            &round,
            &committee.keys[usize::from(seat)],
            false,
        )
    };
    let mut source = start(seat);
    let mut other = start((seat + 1) % 4);
    let slot = hex::encode(round.slot());
    let keys = source.home.open_child("keys").unwrap();
    let records = source.home.open_child("deliveries").unwrap();
    let key_lock = keys
        .open_existing_lock(format!("recipient-{slot}-{seat:02}.lock"))
        .unwrap();
    key_lock.try_lock().unwrap();
    let lock_row = |dealer: u8| {
        let file = records
            .open_existing_lock(format!("row-{slot}-{dealer:02}-{seat:02}.lock"))
            .unwrap();
        file.try_lock().unwrap();
        file
    };
    let row_lock = lock_row(dealers[0]);
    source.session.retry_rows(&source.home, &source.key);
    assert!(source.session.rows.is_none());
    for op in [&mut source, &mut other] {
        op.session
            .authorize(&op.inbox, &op.home, &op.key, &parent, control)
            .unwrap();
    }
    assert!(source.session.rows.is_none());
    drop(key_lock);
    source.session.retry_rows(&source.home, &source.key);
    let request = Packet::request(&round, ROWS, 0);
    let partial = source.session.serve(other.session.me, &request).unwrap();
    let partial_proof = decode::<OpeningV1>(&partial.body).unwrap();
    assert_eq!(partial_proof.reveals.len(), dealers.len() - 1);
    assert_eq!(
        source.session.pending_rows[&seat],
        BTreeSet::from([dealers[0]])
    );
    assert!(
        other
            .session
            .receive(&other.inbox, &other.key, seat, roundtrip(partial), false)
            .is_some()
    );
    assert!(other.session.needs(seat, ROWS));
    assert_eq!(
        other.session.pending_rows[&seat],
        BTreeSet::from([dealers[0]])
    );

    // Even if a previously recovered delivery becomes busy, its verified
    // row stays available. No participant, signing operation or redraw is needed.
    drop(row_lock);
    let _busy_previous = lock_row(dealers[1]);
    source.session.retry_rows(&source.home, &source.key);
    let complete = source.session.serve(other.session.me, &request).unwrap();
    let complete_proof = decode::<OpeningV1>(&complete.body).unwrap();
    assert_eq!(
        complete_proof
            .reveals
            .iter()
            .map(|r| r.dealer)
            .collect::<Vec<_>>(),
        dealers
    );
    assert!(
        other
            .session
            .receive(&other.inbox, &other.key, seat, roundtrip(complete), false)
            .is_some()
    );
    assert!(!other.session.needs(seat, ROWS));
    assert!(!source.session.pending_rows.contains_key(&seat));
    assert!(source.session.participant.is_none());
    for peer in 0..round.keys().len() as u8 {
        if !other.session.needs(peer, ROWS) {
            continue;
        }
        let mut op = start(peer);
        op.session
            .authorize(&op.inbox, &op.home, &op.key, &parent, control)
            .unwrap();
        let response = op.session.serve(other.session.me, &request).unwrap();
        assert!(
            other
                .session
                .receive(&other.inbox, &other.key, peer, roundtrip(response), false)
                .is_some()
        );
    }
    other.session.finish(&other.inbox).unwrap();
    frozen
        .verify_opening(other.session.opening.as_deref().unwrap())
        .unwrap();
}

#[test]
fn bounded_packets_reject_wrong_offsets_totals_and_oversize() {
    let round = NativeFinalityFixture::start_pq_beacon("live-pq-packets").pq_beacon_round();
    let payload = vec![17; MAX_FREEZE_BYTES];
    let get = Packet::request(&round, FREEZE, 0);
    let mut partial = Partial::default();
    let first = roundtrip(get.reply(&payload).unwrap());
    let step = first.body.len();
    let next = Packet::request(&round, FREEZE, step);
    assert!(
        partial
            .accept(roundtrip(next.reply(&payload).unwrap()))
            .is_none()
    );
    assert_eq!(partial.offset(), 0);
    assert!(partial.accept(first).is_none());
    assert!(
        partial
            .accept(roundtrip(get.reply(&payload).unwrap()))
            .is_none()
    );
    assert_eq!(partial.offset(), step);
    partial.expire(Instant::now() + Duration::from_secs(9));
    assert_eq!(partial.offset(), 0);
    assert!(
        partial
            .accept(roundtrip(get.reply(&payload).unwrap()))
            .is_none()
    );
    while partial.offset() > 0 {
        let get = Packet::request(&round, FREEZE, partial.offset());
        if let Some(bytes) = partial.accept(roundtrip(get.reply(&payload).unwrap())) {
            assert_eq!(bytes, payload);
        }
    }
    let mut invalid = get.reply(&payload).unwrap();
    invalid.total += 1;
    assert!(Packet::decode(&invalid.encode().unwrap()).is_none());
    // A longer frame is refused by its length alone. The chunk limit also refuses the body of
    // any such packet, so check the frame bound by itself as well as the complete decoder.
    assert!(Packet::frame_limits(&vec![0; MAX_PACKET_BYTES]).is_some());
    assert!(Packet::frame_limits(&vec![0; MAX_PACKET_BYTES + 1]).is_none());
    let mut oversized = get.reply(&payload).unwrap();
    oversized.body = vec![17; MAX_PACKET_BYTES];
    assert!(oversized.encode().is_none());
    let frame = norito::encode_canonical(&oversized).unwrap();
    assert!(norito::decode_canonical::<Packet>(&frame).is_ok());
    assert!(Packet::decode(&frame).is_none());
    assert!(Packet::decode(&Packet::request(&round, 0, 0).encode().unwrap()).is_none());
    assert!(Packet::decode(&Packet::request(&round, DELIVERY, 1).encode().unwrap()).is_none());
}

// Exercise the same encrypted exchanges in the funded Kura rotation. Each
// seat has independent keys and records. Rebuild recipients from disk after
// consensus selects a table, without access to the original dealer objects.
pub(in crate::sumeragi::pq_beacon) struct Committee {
    root: tempfile::TempDir,
    round: RoundV1,
    keys: Vec<KeyPair>,
    pub(in crate::sumeragi::pq_beacon) proposal: ProposalV1,
}
impl Committee {
    pub(in crate::sumeragi::pq_beacon) fn prepare(round: RoundV1, keys: &[KeyPair]) -> Self {
        let root = tempfile::tempdir().unwrap();
        let keys = round
            .keys()
            .iter()
            .map(|k| keys.iter().find(|s| s.public_key() == k).unwrap().clone())
            .collect::<Vec<_>>();
        let mut ops = keys
            .iter()
            .enumerate()
            .map(|(i, key)| {
                let dir = root.path().join(i.to_string());
                std::fs::create_dir(&dir).unwrap();
                Operator::start(&dir, &round, key, true)
            })
            .collect::<Vec<_>>();
        for kind in [REG, DELIVERY, RECEIPT, DEAL] {
            exchange(&mut ops, kind);
        }
        for op in &mut ops {
            op.session.prepare(&op.inbox).unwrap();
        }
        exchange(&mut ops, FREEZE);
        let wire = ops[0].session.proposal.take().unwrap();
        let control = ControlWitness::try_from_slice(&round.freeze_marker(&wire).unwrap()).unwrap();
        Self {
            root,
            round,
            keys,
            proposal: ProposalV1 { wire, control },
        }
    }
    pub(in crate::sumeragi::pq_beacon) fn open(self, parent: &VerifiedSumeragiBlock) -> Vec<u8> {
        let mut ops = self
            .keys
            .iter()
            .enumerate()
            .map(|(i, key)| {
                let mut op = Operator::start(
                    &self.root.path().join(i.to_string()),
                    &self.round,
                    key,
                    false,
                );
                op.session
                    .authorize(&op.inbox, &op.home, key, parent, self.proposal.control())
                    .unwrap();
                op
            })
            .collect::<Vec<_>>();
        exchange(&mut ops, ROWS);
        let mut draw = None;
        for op in &mut ops {
            op.session.finish(&op.inbox).unwrap();
            let result = op
                .session
                .producer
                .as_ref()
                .unwrap()
                .frozen()
                .verify_opening(op.session.opening.as_ref().unwrap())
                .unwrap();
            assert_eq!(*draw.get_or_insert(result), result);
        }
        ops[0].session.opening.take().unwrap()
    }
}

#[test]
fn replacement_peers_restore_public_evidence_after_every_old_voter_retires() {
    let mut chain = NativeFinalityFixture::start_pq_beacon("public-catch-up");
    let round = chain.pq_beacon_round();
    let committee = Committee::prepare(round.clone(), &fixture::validators());
    let freeze = committee.proposal.wire.clone();
    let marker = round.freeze_marker(&freeze).unwrap();
    let control = ControlWitness::try_from_slice(&marker).unwrap();
    let mut verifier = chain.verifier();
    let block = chain.block_with_submitted_work(chain.next_header());
    let certified = chain.certify_beacon_freeze(block, &marker);
    let parent = verifier.verify(&certified).unwrap();
    // This consumes the entire incumbent committee, including its custody.
    let opening = committee.open(&parent);
    let voter = || KeyPair::random_with_algorithm(iroha_crypto::Algorithm::MlDsa);
    let root = tempfile::tempdir().unwrap();
    let relay = Operator::start(root.path(), &round, &voter(), false);
    publish_beacon(&relay.inbox.archive, round.boundary() - 2, &freeze).unwrap();
    publish_beacon(&relay.inbox.archive, round.boundary() - 1, &opening).unwrap();
    for kind in [REG, DELIVERY, RECEIPT, DEAL, ROWS] {
        assert!(archived(&relay.inbox, &Packet::request(&round, kind, 0)).is_none());
    }

    let scratch = tempfile::tempdir().unwrap();
    let mut joiner = Operator::start(scratch.path(), &round, &voter(), false);
    let peers = [
        PeerId::new(relay.key.public_key().clone()),
        PeerId::new(voter().public_key().clone()),
    ];
    let now = Instant::now();
    let session = &mut joiner.session;
    assert!(session.me.is_none());
    assert!(session.public_request(peers.iter(), now).is_none());
    session.select(Some(control));
    let (stalled, first) = session.public_request(peers.iter(), now).unwrap();
    // A relay that alternates declared lengths cannot keep the only
    // catch-up transfer alive by repeating the first chunk.
    let large = vec![0; 96 * 1024];
    let initial = || roundtrip(first.reply(&large).unwrap());
    assert!(
        session
            .receive_public(&joiner.inbox, &stalled, initial(), now)
            .is_none()
    );
    let (_, next) = session.public_request(peers.iter(), now).unwrap();
    assert!(next.offset > 0);
    let later = now + Duration::from_secs(6);
    let changed = roundtrip(next.reply(&large[1..]).unwrap());
    for packet in [changed, initial()] {
        assert!(
            session
                .receive_public(&joiner.inbox, &stalled, packet, later)
                .is_none()
        );
    }
    assert_eq!(
        session
            .public_request(peers.iter(), later)
            .unwrap()
            .1
            .offset,
        next.offset
    );
    let now = now + Duration::from_secs(9);
    let (peer, request) = session.public_request(peers.iter(), now).unwrap();
    assert_ne!(stalled, peer);
    assert_eq!(request.body, control.as_slice());
    let reply = || roundtrip(archived(&relay.inbox, &request).unwrap());
    assert!(
        session
            .receive_public(&joiner.inbox, &stalled, reply(), now)
            .is_none()
    );
    let mut private = reply();
    private.kind = DELIVERY;
    assert!(
        session
            .receive_public(&joiner.inbox, &peer, private, now)
            .is_none()
    );
    let mut corrupt = reply();
    corrupt.body[0] ^= 1;
    assert!(
        session
            .receive_public(&joiner.inbox, &peer, corrupt, now)
            .is_none()
    );
    assert!(session.proposal.is_none());
    assert!(session.producer.is_none());
    for expected in [FREEZE, OPENING] {
        loop {
            let (peer, request) = session.public_request(peers.iter(), now).unwrap();
            assert_eq!(request.kind, expected);
            let response = roundtrip(archived(&relay.inbox, &roundtrip(request)).unwrap());
            let done = response.offset as usize + response.body.len() == response.total as usize;
            assert_eq!(
                session
                    .receive_public(&joiner.inbox, &peer, response, now)
                    .is_some(),
                done
            );
            if done {
                break;
            }
        }
        if expected == FREEZE {
            assert!(session.rows.is_none());
            assert!(session.producer.is_none());
            session
                .authorize(&joiner.inbox, &joiner.home, &joiner.key, &parent, &control)
                .unwrap();
        }
    }
    assert!(session.public_request(peers.iter(), now).is_none());
    assert_eq!(session.opening.as_ref(), Some(&opening));
    assert!(session.rows.is_none());
    assert!(session.participant.is_none());
}

#[test]
fn exclusive_custody_survives_restart_and_refuses_missing_children() {
    let scratch = tempfile::tempdir().unwrap();
    let home = PrivateDirectory::open_or_create(scratch.path().join("custody")).unwrap();
    assert!(Custody::acquire(home.retain().unwrap()).is_err());
    provision(&home).unwrap();
    let first = Custody::acquire(home.retain().unwrap()).unwrap();
    assert!(Custody::acquire(home.retain().unwrap()).is_err());
    drop(first);
    let second = Custody::acquire(home.retain().unwrap()).unwrap();
    #[cfg(windows)]
    {
        // The retained child prevents removal for the lifetime of this operator.
        let original = second.keys.identity().unwrap();
        let error = home.open_child("keys").unwrap().remove_empty().unwrap_err();
        assert_eq!(error.raw_os_error(), Some(32));
        second.original().unwrap();
        assert_eq!(
            home.open_child("keys").unwrap().identity().unwrap(),
            original
        );
        drop(second);
    }
    home.open_child("keys").unwrap().remove_empty().unwrap();
    #[cfg(not(windows))]
    {
        assert!(second.original().is_err());
        drop(second);
    }
    assert!(!home.path().join("keys").try_exists().unwrap());
    assert!(Custody::acquire(home.retain().unwrap()).is_err());
    assert!(!home.path().join("keys").try_exists().unwrap());
}

#[test]
fn maximum_committee_transfers_real_deals_and_a_complete_freeze() {
    use iroha_model_base::topology::MAX_VALIDATORS_PER_HEIGHT;

    let round = NativeFinalityFixture::start_pq_beacon_with_seats(
        "live-pq-max-transfer",
        MAX_VALIDATORS_PER_HEIGHT,
    )
    .pq_beacon_round();
    let tmp = tempfile::tempdir().unwrap();
    // The four-seat fixture keys also occur in the larger sorted fixture,
    // but their numeric seats need not be the same.
    let mut homes = fixture::validators()
        .into_iter()
        .take(2)
        .enumerate()
        .map(|(i, key)| {
            let dir = tmp.path().join(i.to_string());
            std::fs::create_dir(&dir).unwrap();
            Operator::start(&dir, &round, &key, true)
        })
        .collect::<Vec<_>>();
    let a = homes[0].session.me.unwrap();
    let b = homes[1].session.me.unwrap();
    assert_ne!(a, b);
    for (from, to, kind) in [(0, 1, REG), (1, 0, DELIVERY), (0, 1, RECEIPT)] {
        let sender = homes[from].session.me.unwrap();
        let receiver = homes[to].session.me;
        let mut offset = 0;
        loop {
            let get = roundtrip(Packet::request(&round, kind, offset));
            let reply = roundtrip(homes[from].session.serve(receiver, &get).unwrap());
            let total = reply.total as usize;
            offset += reply.body.len();
            let dest = &mut homes[to];
            let accepted = dest
                .session
                .receive(&dest.inbox, &dest.key, sender, reply, true);
            assert_eq!(
                accepted.is_some(),
                offset == total,
                "kind {kind} through {offset}/{total}"
            );
            if offset == total {
                break;
            }
        }
    }
    assert!(!homes[1].session.needs(a, RECEIPT));
    let proposal = fixture::proposal(&round);
    let dealer = proposal
        .deals
        .iter()
        .find(|deal| deal.commitment.dealer != a)
        .unwrap()
        .clone();
    let source = dealer.commitment.dealer;
    let qualified = norito::encode_canonical(&Qualified { deal: dealer }).unwrap();
    let wire = norito::encode_canonical(&proposal).unwrap();
    let dest = &mut homes[0];
    for (kind, bytes) in [(DEAL, &qualified), (FREEZE, &wire)] {
        let mut offset = 0;
        let mut packets = 0;
        while offset < bytes.len() {
            let request = roundtrip(Packet::request(&round, kind, offset));
            let part = roundtrip(request.reply(bytes).unwrap());
            offset += part.body.len();
            packets += 1;
            let accepted = dest
                .session
                .receive(&dest.inbox, &dest.key, source, part, false);
            assert_eq!(accepted.is_some(), offset == bytes.len());
        }
        assert!(packets > 1);
    }
    assert!(dest.session.deals.contains_key(&source));
    assert_eq!(dest.session.proposal.as_ref(), Some(&wire));
    let control = ControlWitness::try_from_slice(&round.freeze_marker(&wire).unwrap()).unwrap();
    let original = dest
        .inbox
        .read(round.boundary() - 2, Some(&control), MAX_FREEZE_BYTES)
        .unwrap();
    assert_eq!(original.as_slice(), wire.as_slice());
}

#[test]
fn input_wait_warns_for_stalled_and_advancing_chains_with_one_cooldown() {
    let mut wait = InputWait::default();
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    assert_eq!(wait.failed(start, 7), None);
    assert_eq!(wait.failed(at(14), 9), None);
    wait.recovered();
    assert_eq!(wait.failed(at(15), 10), None);
    assert_eq!(wait.failed(at(18), 13), Some(Duration::from_secs(3)));
    assert_eq!(wait.failed(at(19), 20), None);
    wait.recovered();
    assert_eq!(wait.failed(at(20), 21), None);
    assert_eq!(wait.failed(at(77), 21), None);
    assert_eq!(wait.failed(at(78), 21), Some(Duration::from_secs(58)));
    wait.recovered();
    assert_eq!(wait.failed(at(140), 21), None);
    assert_eq!(wait.failed(at(155), 21), Some(Duration::from_secs(15)));
}
