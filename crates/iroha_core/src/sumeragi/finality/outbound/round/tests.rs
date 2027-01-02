//! Four seats with four folders exchange encoded packets until every one has the certificate.

use iroha_crypto::{Algorithm, KeyPair, PublicKey};
use iroha_data_model::NetworkId;

use super::{
    super::{
        OutboundAggregateV1, enroll,
        tests::{bls_chain, made_up, statement},
    },
    *,
};
use crate::{
    smartcontracts::isi::sccp::forgery::tests::keys as seat_keys,
    sumeragi::test_chain::CertifiedTestChain,
};

/// The key that votes for seat `index`. A seed of zeros is no key material.
fn voter(index: usize) -> PublicKey {
    let seed = u8::try_from(index + 1).unwrap();
    KeyPair::from_seed(vec![seed; 32], Algorithm::MlDsa)
        .public_key()
        .clone()
}

struct Seats {
    root: tempfile::TempDir,
    network: NetworkId,
    now: Instant,
    rounds: Vec<Round>,
}

impl Seats {
    fn new(chain: &CertifiedTestChain) -> Self {
        let root = tempfile::tempdir().unwrap();
        for (index, key) in seat_keys().iter().enumerate() {
            enroll(&root.path().join(index.to_string()), &voter(index), key).unwrap();
        }
        let mut seats = Self {
            root,
            network: chain.network_id(),
            now: Instant::now(),
            rounds: Vec::new(),
        };
        seats.rounds = (0..4).map(|index| seats.start(index)).collect();
        seats
    }

    fn start(&self, index: usize) -> Round {
        let path = self.root.path().join(index.to_string());
        Round::new(
            Arc::new(OutboundStoreV1::open(&path, self.network).unwrap()),
            Some(OutboundSignerV1::open(&path, self.network, &voter(index)).unwrap()),
            self.now,
        )
        .unwrap()
    }

    fn admit(&mut self, index: usize, blocks: &[OutboundBlockV1]) {
        let heights = blocks
            .iter()
            .map(|block| OutboundHeightV1::Final(Box::new(block.clone())))
            .collect();
        self.rounds[index].admit(heights, self.now).unwrap();
    }

    /// Deliver over the wire to `to`, and the answers back to `from`.
    fn deliver(&mut self, from: usize, to: usize, messages: &[MessageV1]) {
        for message in messages {
            let message = MessageV1::decode(&message.encode().unwrap()).unwrap();
            let Received::Answer(answers) = self.rounds[to].receive(message).unwrap() else {
                panic!("an honest packet is never wrong");
            };
            for answer in answers {
                let answer = MessageV1::decode(&answer.encode().unwrap()).unwrap();
                assert_eq!(
                    self.rounds[from].receive(answer).unwrap(),
                    Received::Answer(Vec::new())
                );
            }
        }
    }

    fn aggregate(&self, index: usize, height: u64) -> Option<OutboundAggregateV1> {
        self.rounds[index].store.aggregate(height).unwrap()
    }
}

/// The first certificate that shares alone make: four signers, four folders, one real block.
#[test]
fn four_seats_certify_real_final_blocks() {
    let chain = bls_chain(3);
    let blocks = [statement(&chain, 2), statement(&chain, 3)];
    let mut seats = Seats::new(&chain);
    for index in 0..4 {
        seats.admit(index, &blocks);
    }
    for from in 0..4 {
        let shares = seats.rounds[from].sign().unwrap();
        assert_eq!(shares.len(), 1, "two shares in one packet");
        for to in (0..4).filter(|to| *to != from) {
            seats.deliver(from, to, &shares);
        }
    }
    for index in 0..4 {
        assert_eq!(seats.rounds[index].finish().unwrap(), 2);
        assert_eq!(seats.rounds[index].waiting(), 0);
        for block in &blocks {
            let aggregate = seats.aggregate(index, block.height()).unwrap();
            block.check(aggregate).unwrap();
            assert_eq!(aggregate.signers.count_ones(), 3);
        }
    }
}

/// An idle chain: lost shares come again by time, without a further block.
#[test]
fn a_seat_that_missed_every_share_asks_by_time_until_it_has_the_certificate() {
    let chain = bls_chain(2);
    let block = statement(&chain, 2);
    let mut seats = Seats::new(&chain);
    for index in 0..4 {
        seats.admit(index, std::slice::from_ref(&block));
        seats.rounds[index].sign().unwrap();
    }
    assert_eq!(
        seats.rounds[0].ask(seats.now),
        None,
        "first the shares may arrive"
    );
    let mut pauses = Vec::new();
    for to in 1..4 {
        let mut pause = Duration::ZERO;
        let ask = loop {
            if let Some(ask) = seats.rounds[0].ask(seats.now) {
                break ask;
            }
            pause += Duration::from_millis(50);
            seats.now += Duration::from_millis(50);
        };
        pauses.push(pause);
        assert_eq!(ask, MessageV1::Want { from: 2, count: 1 });
        assert_eq!(seats.rounds[0].finish().unwrap(), usize::from(to > 2));
        seats.deliver(0, to, &[ask]);
    }
    assert_eq!(pauses.len(), 3);
    assert!(pauses.is_sorted() && pauses[2] > pauses[0]);
    block.check(seats.aggregate(0, 2).unwrap()).unwrap();
}

/// A node without a key, and a seat that was away, take finished aggregates.
#[test]
fn a_late_node_takes_the_finished_aggregates() {
    let chain = bls_chain(3);
    let blocks = [statement(&chain, 2), statement(&chain, 3)];
    let mut seats = Seats::new(&chain);
    for index in 0..3 {
        seats.admit(index, &blocks);
        let shares = seats.rounds[index].sign().unwrap();
        for to in (0..3).filter(|to| *to != index) {
            // Seats that are not at this height yet drop the share and ask later.
            seats.deliver(index, to, &shares);
        }
    }
    seats.now += FIRST_PAUSE;
    for index in 0..3 {
        if let Some(ask) = seats.rounds[index].ask(seats.now) {
            for to in (0..3).filter(|to| *to != index) {
                seats.deliver(index, to, std::slice::from_ref(&ask));
            }
        }
        seats.rounds[index].finish().unwrap();
        assert_eq!(seats.rounds[index].waiting(), 0);
    }
    seats.rounds[3].set_signer(None);
    seats.admit(3, &blocks);
    assert!(seats.rounds[3].sign().unwrap().is_empty());
    seats.now += FIRST_PAUSE;
    let ask = seats.rounds[3].ask(seats.now).unwrap();
    assert_eq!(ask, MessageV1::Want { from: 2, count: 2 });
    seats.deliver(3, 0, &[ask]);
    assert_eq!(seats.rounds[3].waiting(), 0);
    assert_eq!(seats.aggregate(3, 3), seats.aggregate(0, 3));
}

/// R5 and R7: what a bad peer sends is neither counted nor stored, and good shares still count.
#[test]
fn wrong_shares_and_forged_aggregates_change_nothing() {
    let chain = bls_chain(2);
    let block = statement(&chain, 2);
    let mut seats = Seats::new(&chain);
    for index in 0..4 {
        seats.admit(index, std::slice::from_ref(&block));
    }
    let shares: Vec<_> = (0..4)
        .flat_map(|index| seats.rounds[index].sign().unwrap())
        .collect();
    let MessageV1::Shares(second) = &shares[1] else {
        unreachable!()
    };
    let wrong = MessageV1::Shares(vec![OutboundShareV1 {
        position: 3,
        ..second[0]
    }]);
    let forged = MessageV1::Aggregates(vec![OutboundAggregateV1 {
        height: 2,
        signers: 0b0111,
        signature: second[0].signature,
    }]);
    for bad in [wrong, forged] {
        assert_eq!(seats.rounds[0].receive(bad).unwrap(), Received::Wrong);
    }
    assert_eq!(seats.aggregate(0, 2), None);
    assert_eq!(seats.rounds[0].finish().unwrap(), 0);
    seats.deliver(3, 0, &shares[3..]);
    seats.deliver(1, 0, &shares[1..2]);
    assert_eq!(seats.rounds[0].finish().unwrap(), 1);
    assert_eq!(seats.aggregate(0, 2).unwrap().signers, 0b1011);
}

/// A seat that restarts between its signature and the certificate signs the same value again.
#[test]
fn a_restarted_seat_serves_the_same_share() {
    let chain = bls_chain(2);
    let block = statement(&chain, 2);
    let mut seats = Seats::new(&chain);
    seats.admit(1, std::slice::from_ref(&block));
    let first = seats.rounds[1].sign().unwrap();
    let old = seats.rounds.remove(1);
    drop(old);
    let again = seats.start(1);
    seats.rounds.insert(1, again);
    seats.admit(1, std::slice::from_ref(&block));
    assert_eq!(seats.rounds[1].sign().unwrap(), first);
    let ask = MessageV1::Want { from: 2, count: 1 };
    assert_eq!(
        seats.rounds[1].receive(ask).unwrap(),
        Received::Answer(first)
    );
}

/// One height that nobody completes does not hide the later ones from the requests.
#[test]
fn requests_walk_over_all_missing_heights() {
    let chain = bls_chain(2);
    let keys = seat_keys();
    let mut seats = Seats::new(&chain);
    let blocks: Vec<_> = [2, 3, 70, 200]
        .into_iter()
        .map(|height| made_up(height, 1, &keys))
        .collect();
    seats.admit(0, &blocks);
    let mut asked = Vec::new();
    for _ in 0..4 {
        seats.now += LONGEST_PAUSE;
        asked.push(seats.rounds[0].ask(seats.now).unwrap());
    }
    let want = |from, count| MessageV1::Want { from, count };
    assert_eq!(asked, [want(2, 2), want(70, 1), want(200, 1), want(2, 2)]);
    seats.rounds[0].ask_soon(seats.now);
    assert_eq!(seats.rounds[0].pause, FIRST_PAUSE);
}

/// One block that cannot be read costs only its own certificate, and is read again later.
#[test]
fn an_unreadable_height_does_not_hold_up_the_others() {
    let chain = bls_chain(2);
    let keys = seat_keys();
    let mut seats = Seats::new(&chain);
    let round = &mut seats.rounds[0];
    let mut now = seats.now;
    let mut reads = Vec::new();
    let mut load =
        |round: &mut Round, now: Instant, bad: &[u64], error: fn() -> OutboundErrorV1| {
            reads.clear();
            let result = round.load_from(80, now, &mut |first, last| {
                reads.push((first, last));
                if (first..=last).any(|height| bad.contains(&height)) {
                    return Err((error(), true));
                }
                Ok((first..=last)
                    .map(|height| OutboundHeightV1::Final(Box::new(made_up(height, 1, &keys))))
                    .collect())
            });
            (result, reads.len())
        };
    let broken = || OutboundErrorV1::Source("certified result differs");

    // The first batch is read once, then height by height: only the bad one is missing.
    let first = round.loaded + 1;
    let (more, count) = load(round, now, &[7], broken);
    assert!(more.expect("one unreadable block must not hold up the others"));
    assert_eq!(count, 1 + MAX_BATCH);
    assert_eq!(round.loaded, first + MAX_BATCH as u64 - 1);
    assert_eq!(round.waiting(), MAX_BATCH - 1);
    assert!(!round.pending.contains_key(&7));
    let (more, _) = load(round, now, &[7], broken);
    assert!(!more.unwrap());
    assert_eq!((round.loaded, round.waiting()), (80, 78));

    // Nothing to do before its time; then it is read alone.
    assert!(!round.may_load(80, now).unwrap());
    now += REFUSED_PAUSE;
    assert!(round.may_load(80, now).unwrap());
    let (more, count) = load(round, now, &[7], broken);
    assert!(more.unwrap());
    assert_eq!(count, 1);
    assert!(!round.may_load(80, now).unwrap());
    now += REFUSED_PAUSE;
    load(round, now, &[], broken).0.unwrap();
    assert!(round.pending.contains_key(&7) && round.refused.is_empty());

    // A busy source or a stopping node says nothing about a block.
    let mut other = seats.rounds.remove(1);
    let busy = || OutboundErrorV1::Storage(std::io::ErrorKind::WouldBlock.into());
    let (result, count) = load(&mut other, now, &[7], busy);
    assert!(matches!(result, Err(OutboundErrorV1::Storage(_))));
    assert_eq!((count, other.waiting(), other.refused.len()), (1, 0, 0));
    let stopped = other.load_from(80, now, &mut |_, _| Err((broken(), false)));
    assert!(stopped.is_err() && other.refused.is_empty());

    // When every block is unreadable, the fault is not in the blocks.
    let all: Vec<_> = (0..=80).collect();
    while other.loaded < 80 {
        let (result, _) = load(&mut other, now, &all, broken);
        if result.is_err() {
            break;
        }
    }
    assert!(other.loaded < 80);
    assert_eq!(other.refused.len(), MAX_REFUSED);
}

/// Shares that make no certificate are collected anew and do not stop the next height.
#[test]
fn a_height_without_a_valid_certificate_does_not_hold_up_the_next() {
    let chain = bls_chain(3);
    let blocks = [statement(&chain, 2), statement(&chain, 3)];
    let mut seats = Seats::new(&chain);
    for index in 0..4 {
        seats.admit(index, &blocks);
    }
    let shares: Vec<_> = (0..4)
        .map(|index| seats.rounds[index].sign().unwrap())
        .collect();
    for from in 1..4 {
        seats.deliver(from, 0, &shares[from]);
    }
    let pending = seats.rounds[0].pending.get_mut(&2).unwrap();
    let swapped = pending.shares[&1];
    pending.shares.insert(0, swapped);
    let settled = seats.rounds[0]
        .finish()
        .expect("one bad certificate must not stop the next");
    assert_eq!(settled, 1);
    assert_eq!(seats.aggregate(0, 2), None);
    assert!(seats.aggregate(0, 3).is_some());
    // Only the seat's own share of height 2 is left. Two others complete it.
    assert_eq!(seats.rounds[0].pending[&2].shares.len(), 1);
    for from in 1..3 {
        seats.deliver(from, 0, &shares[from]);
    }
    assert_eq!(seats.rounds[0].finish().unwrap(), 1);
    assert!(seats.aggregate(0, 2).is_some());
}
