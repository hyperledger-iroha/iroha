//! What an operator sees of the worker, and who may use its queues.

use iroha_crypto::{Algorithm, KeyPair};

use super::{
    super::{OutboundShareV1, chain_tests::grow, enroll, tests::bls_chain},
    *,
};
use crate::{
    smartcontracts::isi::sccp::forgery::tests::{
        keys as seat_keys, ml_dsa_member_chain, ml_dsa_voters,
    },
    sumeragi::test_chain::CertifiedTestChain,
};

fn task<'t>(chain: &'t CertifiedTestChain, identity: &'t PeerId, folder: &'t Path) -> Task<'t> {
    Task {
        state: chain.state(),
        identity,
        folder,
        worker: None,
        health: Health::default(),
    }
}

/// Both metrics tell of a folder that cannot be opened, of a missing key and of a panic.
#[test]
fn a_node_that_serves_or_signs_nothing_says_so() {
    let (mut chain, _) = ml_dsa_member_chain(2);
    grow(&mut chain, 2);
    let after_genesis = chain.state().committed_height() - 1;
    assert!(after_genesis > 0);
    let root = tempfile::tempdir().unwrap();
    let voter = &ml_dsa_voters()[0];
    let seated = PeerId::new(voter.public_key().clone());
    let sign = |worker: &mut Worker| {
        worker.sign(Instant::now());
        Ok(())
    };

    let file = root.path().join("file");
    std::fs::write(&file, b"no folder").unwrap();
    let mut broken = task(&chain, &seated, &file);
    assert!(matches!(broken.step(sign), Step::Failed(_)));
    assert!(
        broken.health.signer_missing(),
        "an unusable folder must be reported"
    );
    assert_eq!(broken.health.waiting, after_genesis);

    // The folder is there, but it holds no key; then the key is there too.
    let folder = root.path().join("outbound");
    let mut keyless = task(&chain, &seated, &folder);
    assert!(matches!(keyless.step(sign), Step::Worked));
    assert!(keyless.health.signer_missing());
    assert_eq!(keyless.health.waiting, after_genesis);
    drop(keyless);
    let folder = root.path().join("enrolled");
    enroll(&folder, voter.public_key(), &seat_keys()[0]).unwrap();
    let mut good = task(&chain, &seated, &folder);
    assert!(matches!(good.step(sign), Step::Worked));
    assert!(good.health.seated && !good.health.signer_missing());

    assert!(matches!(
        good.step(|_| panic!("test of a broken worker")),
        Step::Panicked
    ));
    assert!(good.health.signer_missing());
    assert_eq!(good.health.waiting, after_genesis);

    // A node without a seat never misses a signer, but it misses the certificates.
    let stranger = KeyPair::from_seed(vec![9; 32], Algorithm::MlDsa);
    let stranger = PeerId::new(stranger.public_key().clone());
    let mut reader = task(&chain, &stranger, &file);
    assert!(matches!(reader.step(sign), Step::Failed(_)));
    assert!(!reader.health.signer_missing());
    assert_eq!(reader.health.waiting, after_genesis);
}

#[test]
fn a_network_without_outbound_keys_needs_no_folder() {
    let chain = bls_chain(2);
    let identity = chain.validators()[0].0.clone();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("outbound");
    let mut task = task(&chain, &identity, &folder);
    assert!(matches!(task.step(|_| Ok(())), Step::Nothing));
    assert_eq!(task.health, Health::default());
    assert!(!folder.exists());
}

/// A request costs reads and a share costs a signature check: a stranger gets one of the first in
/// a tick and none of the second, and a peer that sent a wrong share is not read for a while.
#[test]
fn a_node_has_one_request_in_a_tick_and_only_a_peer_may_answer() {
    let (mut chain, _) = ml_dsa_member_chain(2);
    grow(&mut chain, 1);
    let voters = ml_dsa_voters();
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("outbound");
    enroll(&folder, voters[0].public_key(), &seat_keys()[0]).unwrap();
    let identity = PeerId::new(voters[0].public_key().clone());
    let mut task = task(&chain, &identity, &folder);
    assert!(matches!(task.step(|_| Ok(())), Step::Worked));
    let worker = task.worker.as_mut().unwrap();
    let now = Instant::now();
    let view = chain.state().view();
    while worker.round.load(&view, now, &|| true).unwrap() {}
    let own = worker.sign(now);
    let [MessageV1::Shares(shares)] = &own[..] else {
        panic!("one packet of shares: {own:?}");
    };

    let packet = |message: &MessageV1| (Arc::new(message.encode().unwrap()), ());
    let want = MessageV1::Want { from: 2, count: 1 };
    let peer = PeerId::new(voters[1].public_key().clone());
    let stranger = KeyPair::from_seed(vec![9; 32], Algorithm::MlDsa);
    let stranger = PeerId::new(stranger.public_key().clone());
    let answers = worker
        .read(
            vec![
                (stranger.clone(), false, packet(&want)),
                (stranger.clone(), false, packet(&want)),
                (peer.clone(), true, packet(&want)),
                (peer.clone(), true, packet(&want)),
            ],
            now,
        )
        .unwrap();
    let share = MessageV1::Shares(vec![shares[0]]);
    assert_eq!(
        answers,
        [(stranger.clone(), share.clone()), (peer.clone(), share)],
        "each node has one request in a tick"
    );

    let wrong = packet(&MessageV1::Shares(vec![OutboundShareV1 {
        position: shares[0].position ^ 1,
        ..shares[0]
    }]));
    let sent = vec![(stranger, false, wrong.clone())];
    assert!(worker.read(sent, now).unwrap().is_empty());
    assert!(
        worker.muted.is_empty(),
        "nobody checks what a stranger answers"
    );
    let sent = vec![
        (peer.clone(), true, wrong),
        (peer.clone(), true, packet(&want)),
    ];
    assert!(worker.read(sent, now).unwrap().is_empty());
    assert!(worker.muted.contains_key(&peer));
    let sent = vec![(peer, true, packet(&want))];
    assert_eq!(worker.read(sent, now + MUTE).unwrap().len(), 1);
}
