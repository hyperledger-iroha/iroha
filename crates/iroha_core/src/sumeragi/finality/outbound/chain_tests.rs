//! The whole way on a chain whose committee votes with ML-DSA-65: final blocks, shares,
//! certificates, and what the readers of `/v1/sccp` answer.

use std::{
    num::NonZeroU64,
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

use iroha_allocation::AllocationBudget;
use iroha_sccp::api::SccpCertificateV1;

use super::{
    round::{Received, Round},
    tests::bls_chain,
    *,
};
use crate::{
    smartcontracts::isi::sccp::{
        forgery::tests::{keys as seat_keys, ml_dsa_member_chain, ml_dsa_voters},
        read::native::{SccpNativeReadControl, SccpNativeReadError, finality as served},
    },
    sumeragi::test_chain::CertifiedTestChain,
};

fn read(
    chain: &CertifiedTestChain,
    height: Option<u64>,
) -> core::result::Result<SccpCertificateV1, SccpNativeReadError> {
    let stop = AtomicBool::new(false);
    let control = SccpNativeReadControl {
        deadline: Instant::now() + Duration::from_secs(60),
        stop: &stop,
    };
    let budget = AllocationBudget::new(128 << 20);
    served(
        &chain.state().view(),
        height.map(|height| NonZeroU64::new(height).unwrap()),
        &budget,
        control,
    )
    .map(|answer| answer.data().clone())
}

/// Commit `blocks` empty blocks, one second apart.
pub(super) fn grow(chain: &mut CertifiedTestChain, blocks: u64) {
    for _ in 0..blocks {
        let tip = chain.committed(chain.height());
        let time = tip.certified_result().header().timestamp_ms() + 1_000;
        chain.commit_at(time, Vec::new());
    }
}

/// One node of each seat, in the order of the voters.
struct Nodes {
    _root: tempfile::TempDir,
    stores: Vec<Arc<OutboundStoreV1>>,
    rounds: Vec<Round>,
}

impl Nodes {
    fn new(chain: &CertifiedTestChain) -> Self {
        let root = tempfile::tempdir().unwrap();
        let (mut stores, mut rounds) = (Vec::new(), Vec::new());
        for (index, (voter, key)) in ml_dsa_voters().iter().zip(seat_keys()).enumerate() {
            let path = root.path().join(index.to_string());
            enroll(&path, voter.public_key(), &key).unwrap();
            let store = Arc::new(OutboundStoreV1::open(&path, chain.network_id()).unwrap());
            let signer =
                OutboundSignerV1::open(&path, chain.network_id(), voter.public_key()).unwrap();
            rounds.push(Round::new(Arc::clone(&store), Some(signer), Instant::now()).unwrap());
            stores.push(store);
        }
        Self {
            _root: root,
            stores,
            rounds,
        }
    }

    /// Every node reads the final blocks, signs and sends its shares to all others.
    fn certify(&mut self, chain: &CertifiedTestChain) {
        let mut sent = Vec::new();
        for round in &mut self.rounds {
            let view = chain.state().view();
            while round.load(&view, Instant::now(), &|| true).unwrap() {}
            sent.push(round.sign().unwrap());
        }
        for (from, shares) in sent.iter().enumerate() {
            for (to, round) in self.rounds.iter_mut().enumerate() {
                for share in shares.iter().filter(|_| from != to) {
                    assert_eq!(
                        round.receive(share.clone()).unwrap(),
                        Received::Answer(Vec::new())
                    );
                }
            }
        }
        for round in &mut self.rounds {
            round.finish().unwrap();
            assert_eq!(round.waiting(), 0);
        }
    }
}

/// The milestone of the share round: a chain with ML-DSA-65 votes from its first block answers
/// with certificates that the destination relation accepts.
#[test]
fn an_ml_dsa_chain_serves_certificates_that_destinations_accept() {
    let (mut chain, _) = ml_dsa_member_chain(2);
    grow(&mut chain, 3);
    let tip = chain.height();
    assert!(matches!(
        read(&chain, Some(tip)),
        Err(SccpNativeReadError::Unavailable(_))
    ));
    let mut nodes = Nodes::new(&chain);
    nodes.certify(&chain);
    chain
        .kura()
        .attach_outbound_certificates(Arc::clone(&nodes.stores[0]));
    for height in 2..=tip {
        let certificate = read(&chain, Some(height)).unwrap();
        let verified = verify_certificate(
            &chain.instance().0,
            &certificate.qc,
            &certificate.header,
            &certificate.aggregate_signature,
            &certificate.committee,
        )
        .expect("a destination accepts the certificate");
        assert_eq!(verified.result, chain.committed(height).result().0);
        assert!(
            certificate
                .committee
                .is_sorted_by(|left, right| left < right)
        );
        for store in &nodes.stores {
            assert_eq!(
                store.aggregate(height).unwrap().unwrap(),
                nodes.stores[0].aggregate(height).unwrap().unwrap(),
                "all nodes hold the same bytes"
            );
        }
    }
    assert_eq!(
        read(&chain, None).unwrap(),
        read(&chain, Some(tip)).unwrap()
    );

    // The next block has no certificate yet: it is unavailable, and "latest" stays.
    grow(&mut chain, 1);
    assert!(matches!(
        read(&chain, Some(tip + 1)),
        Err(SccpNativeReadError::Unavailable(_))
    ));
    assert_eq!(read(&chain, None).unwrap().height, tip);
    nodes.certify(&chain);
    assert_eq!(read(&chain, None).unwrap().height, tip + 1);
}

/// R6: voter `i` holds key `i`, and the voters are in the reverse order of the keys.
#[test]
fn positions_follow_the_bls_keys_and_not_the_votes() {
    let (mut chain, _) = ml_dsa_member_chain(2);
    grow(&mut chain, 1);
    let voters = ml_dsa_voters();
    assert!(voters.is_sorted_by(|left, right| left.public_key() > right.public_key()));
    let mut nodes = Nodes::new(&chain);
    nodes.certify(&chain);
    let view = chain.state().view();
    let heights = read_final(&view, 2, 2, &|| true).unwrap();
    let [OutboundHeightV1::Final(block)] = &heights[..] else {
        panic!("a height with ML-DSA-65 votes needs shares");
    };
    for (position, key) in seat_keys().iter().enumerate() {
        assert_eq!(
            &block.keys()[position][..],
            key.public_key().try_to_bytes().unwrap().1,
            "R6 must order positions by the BLS keys"
        );
    }
    let aggregate = nodes.stores[0].aggregate(2).unwrap().unwrap();
    assert_eq!(aggregate.signers, 0b0111);
}

/// A chain with BLS votes answers the same bytes with and without the worker's store.
#[test]
fn answers_of_a_bls_chain_do_not_change() {
    let chain = bls_chain(3);
    let before = [None, Some(2), Some(3)].map(|height| read(&chain, height).unwrap());
    let root = tempfile::tempdir().unwrap();
    let store =
        Arc::new(OutboundStoreV1::open(&root.path().join("outbound"), chain.network_id()).unwrap());
    let mut round = Round::new(Arc::clone(&store), None, Instant::now()).unwrap();
    chain.kura().attach_outbound_certificates(store);
    let read_all = || [None, Some(2), Some(3)].map(|height| read(&chain, height).unwrap());
    assert_eq!(read_all(), before);
    assert!(
        !round
            .load(&chain.state().view(), Instant::now(), &|| true)
            .unwrap()
    );
    assert_eq!(round.waiting(), 0);
    assert_eq!(read_all(), before);
}

/// The helper for tests outside this crate serves what the share round makes.
#[test]
fn the_test_certificates_are_those_of_the_share_round() {
    let (mut chain, _) = ml_dsa_member_chain(2);
    grow(&mut chain, 1);
    let mut nodes = Nodes::new(&chain);
    nodes.certify(&chain);
    let seats: Vec<_> = ml_dsa_voters()
        .iter()
        .map(|voter| voter.public_key().clone())
        .zip(seat_keys())
        .collect();
    let (few, all) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    assert!(matches!(
        test_support::certify(&chain, &seats[..2], few.path()),
        Err(OutboundErrorV1::Source("too few seats"))
    ));
    test_support::certify(&chain, &seats, all.path()).unwrap();
    for height in 2..=chain.height() {
        let served = chain.kura().outbound_certificates().unwrap();
        assert_eq!(
            served.aggregate(height).unwrap().unwrap(),
            nodes.stores[0].aggregate(height).unwrap().unwrap()
        );
        read(&chain, Some(height)).unwrap();
    }
}
