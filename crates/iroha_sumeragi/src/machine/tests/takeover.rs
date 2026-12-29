//! Four validators restarted from records that the predecessor release wrote.

use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

use super::{H, I, cluster::Cluster, halts, timeouts};
use crate::{
    api::{Action, HaltReason},
    message::WireMessage,
    preimage,
    safety::{SafetyRecord, predecessor},
    testing::FakeCrypto,
};

const SEATS: [&[u8]; 4] = [
    include_bytes!("../../safety/predecessor/fixtures/fake-idle-first-seat-0.record"),
    include_bytes!("../../safety/predecessor/fixtures/fake-idle-first-seat-1.record"),
    include_bytes!("../../safety/predecessor/fixtures/fake-idle-first-seat-2.record"),
    include_bytes!("../../safety/predecessor/fixtures/fake-idle-first-seat-3.record"),
];
/// The record of seat 0 at height 5 after timeouts up to view 36.
const IDLE_NEXT: &[u8] = include_bytes!("../../safety/predecessor/fixtures/fake-idle-next.record");
/// The views these seats signed a timeout for at height 1.
const SIGNED: [u64; 4] = [36, 36, 37, 36];

/// The kind and view of a message this node signed itself at height 1.
fn own_signature(me: u32, message: &WireMessage) -> Option<(&'static str, u64)> {
    match message {
        WireMessage::Proposal(message) if message.proposal.height == 1 => {
            Some(("proposal", message.proposal.view))
        }
        WireMessage::Vote(vote) if vote.height == 1 && vote.signer == me => {
            Some(("vote", vote.view))
        }
        WireMessage::Timeout(vote) if vote.height == 1 && vote.signer == me => {
            Some(("timeout", vote.view))
        }
        _ => None,
    }
}

/// Stop every node, give it `record`, and start all four again.
fn restart(cluster: &mut Cluster, record: impl Fn(usize) -> Vec<u8>) {
    for seat in 0..4 {
        cluster.crash(seat);
        cluster.nodes[seat].record = Some(record(seat));
    }
    for seat in 0..4 {
        cluster.start(seat);
    }
}

#[test]
fn idle_predecessor_seats_continue_above_every_signed_view() {
    let mut cluster = Cluster::new(4);
    let keys: Vec<_> = cluster.nodes.iter().map(|node| node.key.clone()).collect();
    let signed = Rc::new(RefCell::new(BTreeSet::new()));
    let seen = Rc::clone(&signed);
    cluster.observe = Some(Box::new(move |_, seat, action| {
        if let Action::Send { msg, .. } | Action::Broadcast { msg, .. } = action
            && let Some((kind, view)) = own_signature(u32::try_from(seat).unwrap(), msg)
        {
            seen.borrow_mut().insert((seat, kind, view));
        }
    }));
    signed.borrow_mut().clear();
    restart(&mut cluster, |seat| {
        let (held, bytes) =
            predecessor::take_over(&FakeCrypto::new(), &I, &keys[seat], SEATS[seat], 0).unwrap();
        assert_eq!(held.timeout, Some(SIGNED[seat]));
        bytes
    });
    cluster.run_until(600_000);
    assert!(
        cluster
            .nodes
            .iter()
            .all(|node| node.halted.is_none() && node.evidence == 0)
    );
    assert!(cluster.min_height(&[0, 1, 2, 3]) >= 3);
    let signed = signed.borrow();
    assert!(signed.iter().any(|(_, kind, _)| *kind == "timeout"));
    assert!(signed.iter().any(|(_, kind, _)| *kind == "vote"));
    for (seat, kind, view) in signed.iter() {
        assert!(
            *view > SIGNED[*seat],
            "seat {seat} signed a {kind} in used view {view}"
        );
    }
}

#[test]
fn an_unconverted_predecessor_record_still_halts_a_start() {
    let mut cluster = Cluster::new(4);
    restart(&mut cluster, |seat| SEATS[seat].to_vec());
    assert!(
        cluster
            .nodes
            .iter()
            .all(|node| { node.halted == Some(HaltReason::SafetyRecordCorrupt) })
    );
}

/// Seat 0 stops over block 4, and its converted record starts the core there. Up to the first
/// resend the seat has signed exactly one message: the timeout of view 37 at height 5, one view
/// above the last one of the predecessor. Later views and a second restart are not shown here.
#[test]
fn a_converted_record_starts_over_its_own_tip_and_signs_the_next_height_once() {
    let mut h = H::new(4, |_| 0);
    h.commit_heights(4);
    let key = h.key_at(0);
    let signed = |h: &H| h.log.signatures_by(&key);
    let before = signed(&h).len();
    let start = |h: &mut H, old: &[u8]| {
        let (held, record) = predecessor::take_over(&h.v.crypto, &I, &key, old, 4).unwrap();
        assert_eq!((held.height, held.timeout), (5, Some(36)));
        h.records.insert(key.clone(), record);
        h.restart()
    };

    // The certificate in the fixture names a block that this seat does not hold.
    let refused = start(&mut h, IDLE_NEXT);
    assert_eq!(halts(&refused), [HaltReason::SafetyRecordInconsistent]);
    assert_eq!(signed(&h).len(), before);

    // The same record with the certificate of block 4. `give_back` writes the format of the
    // predecessor, with a timeout one view above the one it reads.
    let mut idle = predecessor::read(&h.v.crypto, &I, &key, IDLE_NEXT).unwrap();
    idle.parent_commit_qc = Some(h.store.last().unwrap().1.clone());
    idle.high_tc = None;
    idle.timeout.as_mut().unwrap().view = 35;
    let idle = idle.encode(&h.v.crypto).unwrap();
    let (_, old) = predecessor::give_back(&h.v.crypto, &I, &key, &idle, 4).unwrap();
    let accepted = start(&mut h, &old.unwrap());
    assert!(halts(&accepted).is_empty());
    assert_eq!((h.height(), h.core.view), (5, 37));

    h.tick(h.local.rebroadcast_interval);
    let sent = timeouts(&h.all);
    assert!(!sent.is_empty());
    assert!(sent.iter().all(|vote| (vote.height, vote.view) == (5, 37)));
    let expected = preimage::tmo_preimage(&I, &h.config(5).epoch.id, 5, 37, None);
    let preimages = signed(&h).split_off(before);
    let preimages = preimages.into_iter().map(|record| record.preimage);
    assert_eq!(preimages.collect::<Vec<_>>(), [expected]);

    // With the timeouts of two more seats it leaves that view like any other seat.
    for seat in [1, 2] {
        let vote = h.timeout(seat, 37, None);
        h.deliver(seat, WireMessage::Timeout(Box::new(vote)));
    }
    assert_eq!(h.core.view, 38);
}

#[test]
fn a_returned_record_never_lowers_the_signed_view() {
    let mut cluster = Cluster::new(4);
    let keys: Vec<_> = cluster.nodes.iter().map(|node| node.key.clone()).collect();
    // With nothing to include, a leader proposes nothing and every view times out.
    cluster.idle = true;
    restart(&mut cluster, |seat| {
        predecessor::take_over(&FakeCrypto::new(), &I, &keys[seat], SEATS[seat], 0)
            .unwrap()
            .1
    });
    cluster.run_until(120_000);
    for seat in 0..4 {
        let current = cluster.nodes[seat].record.clone().unwrap();
        let held =
            predecessor::Held::of(&SafetyRecord::decode(&FakeCrypto::new(), &current).unwrap());
        assert!(held.only_timeouts() && held.timeout.unwrap() > SIGNED[seat] + 1);
        let (_, bytes) =
            predecessor::give_back(&FakeCrypto::new(), &I, &keys[seat], &current, 0).unwrap();
        let read = predecessor::read(&FakeCrypto::new(), &I, &keys[seat], &bytes.unwrap()).unwrap();
        // The predecessor repeats this timeout after a restart, so it lies above all others.
        assert_eq!(read.timeout_view(), held.timeout.map(|view| view + 1));
    }
}
