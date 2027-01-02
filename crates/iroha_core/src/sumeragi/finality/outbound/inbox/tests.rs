//! Nobody fills the place of another.

use iroha_crypto::{Algorithm, KeyPair};

use super::*;

fn peers(first: u8, count: u8) -> Vec<PeerId> {
    (first..first + count)
        .map(|seed| {
            let key = KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519);
            PeerId::new(key.public_key().clone())
        })
        .collect()
}

#[test]
fn a_flood_of_strangers_takes_no_place_of_a_validator() {
    let inbox = Inbox::default();
    let validators = peers(1, 4);
    let strangers = peers(100, 60);
    let registered: BTreeSet<_> = validators.iter().cloned().collect();
    assert!(inbox.take(&registered).is_empty());
    let mut kept = 0;
    for packet in 0..50 {
        for stranger in &strangers {
            kept += usize::from(inbox.push(stranger, packet));
        }
    }
    assert_eq!(kept, STRANGERS, "strangers must not fill the queues");
    // One validator floods too: it has its own queue and no other.
    let flood = (0..50)
        .filter(|packet| inbox.push(&validators[0], *packet))
        .count();
    assert_eq!(flood, PEER_QUEUE);
    for validator in &validators[1..] {
        assert!(inbox.push(validator, 7));
    }

    let taken = inbox.take(&registered);
    let order: Vec<_> = taken
        .iter()
        .map(|(peer, known, _)| (peer, *known))
        .collect();
    let first: BTreeSet<_> = order[..4].iter().map(|(peer, _)| (*peer).clone()).collect();
    assert_eq!(
        first, registered,
        "each validator is read in the first turn"
    );
    let known = order.iter().filter(|(_, known)| *known).count();
    assert_eq!(known, 3 + PEER_QUEUE);
    assert!(order[..known].iter().all(|(_, known)| *known));
    assert_eq!(order.len() - known, TAKE_STRANGERS);
    // The strangers that are left come in the next calls, and then there is room again.
    for left in [24, 16, 8, 0] {
        let waiting: usize = inbox.queues().waiting.values().map(VecDeque::len).sum();
        assert_eq!(waiting, left);
        inbox.take(&registered);
    }
    assert!(inbox.queues().waiting.is_empty());
    assert!(inbox.push(&strangers[0], 1));
}

#[test]
fn more_peers_than_one_call_reads_take_turns() {
    let inbox = Inbox::default();
    let many = peers(1, 100);
    let registered: BTreeSet<_> = many.iter().cloned().collect();
    inbox.take(&registered);
    for peer in &many {
        for packet in 0..2 {
            assert!(inbox.push(peer, packet));
        }
    }
    let mut read = BTreeSet::new();
    for _ in 0..2 {
        let taken = inbox.take(&registered);
        assert_eq!(taken.len(), TAKE_PEERS);
        read.extend(taken.into_iter().map(|(peer, ..)| peer));
    }
    assert_eq!(read, registered, "two calls reach every peer");
    let rest: Vec<_> = core::iter::from_fn(|| {
        let taken = inbox.take(&registered);
        (!taken.is_empty()).then_some(taken)
    })
    .flatten()
    .collect();
    assert_eq!(rest.len(), 200 - 2 * TAKE_PEERS);
}

#[test]
fn packets_of_one_peer_keep_their_order_and_follow_its_registration() {
    let inbox = Inbox::default();
    let peer = &peers(1, 1)[0];
    // Before the worker has named the peers, everybody is a stranger.
    assert!(inbox.push(peer, 1) && inbox.push(peer, 2));
    assert!(!inbox.push(peer, 3));
    let taken = inbox.take(&[peer.clone()].into());
    assert_eq!(taken, [(peer.clone(), true, 1), (peer.clone(), true, 2)]);
    for packet in 0..PEER_QUEUE {
        assert!(inbox.push(peer, packet));
    }
    // A peer that left the network is read as a stranger.
    let taken = inbox.take(&BTreeSet::new());
    assert_eq!(taken.len(), TAKE_STRANGERS);
    assert!(taken.iter().all(|(_, known, _)| !known));
    assert_eq!(inbox.waiting(peer), PEER_QUEUE - TAKE_STRANGERS);
    assert!(!inbox.push(peer, 0));
    // The packets and their transport credit end with the worker.
    inbox.close();
    assert_eq!(inbox.waiting(peer), 0);
    assert!(!inbox.push(peer, 0));
}
