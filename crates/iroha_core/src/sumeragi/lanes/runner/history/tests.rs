use super::*;
use crate::sumeragi::{
    driver::{
        serve::frame,
        traits::{Frame, Net, SendOutcome},
    },
    lanes::runner::LaneRunner,
    net::{FrameCaps, SumeragiIngress},
    test_chain::fixture_keys,
};
use iroha_sumeragi::message::{PayloadRequest, Status, SyncRequest};
use std::sync::mpsc;

fn status(instance: Hash32) -> Frame {
    frame(&WireMessage::Status(Box::new(Status {
        instance,
        height: 1,
        view: 0,
        committed_qc: None,
        high_pqc: None,
        high_tc: None,
        proposal_hash: None,
        want_proposal: false,
        probe: None,
        echo: None,
    })))
    .unwrap()
}

#[test]
fn first_missing_height_requires_an_authenticated_historical_status() {
    let peer = PublicKey::new(vec![4; 48]).unwrap();
    let global = Hash32([2; 32]);
    let old = Hash32([1; 32]);
    let inbox = Inbox {
        global,
        frame_limit: FrameCaps::TRANSPORT.control,
        max_peers: 1,
        peers: Mutex::new(BTreeMap::from([(peer.clone(), Pending::default())])),
        worker: thread::current(),
    };
    let first = status(old);
    let ask = |from: &PublicKey, id, msg: &Frame| inbox.request(from, id, &msg.bytes);
    assert_eq!(
        ask(&PublicKey::new(vec![7; 48]).unwrap(), old, &first),
        Routed::UnknownInstance
    );
    assert_eq!(ask(&peer, global, &first), Routed::UnknownInstance);
    assert_eq!(ask(&peer, Hash32([3; 32]), &first), Routed::Refused);
    assert_eq!(
        ask(&peer, old, &first),
        Routed::Delivered,
        "a lagging peer needs the retired lane's first commit certificate"
    );
    let sync = frame(&WireMessage::SyncRequest(SyncRequest {
        instance: old,
        from_height: 2,
        max_count: 1,
        max_bytes: 5000,
    }))
    .unwrap();
    assert_eq!(ask(&peer, old, &sync), Routed::Refused);
    let second = PublicKey::new(vec![7; 48]).unwrap();
    inbox
        .peers
        .lock()
        .insert(second.clone(), Pending::default());
    assert_eq!(ask(&second, old, &first), Routed::Refused);
    let query = inbox
        .peers
        .lock()
        .get_mut(&peer)
        .unwrap()
        .metadata
        .take()
        .unwrap();
    assert_eq!(
        query,
        Query {
            instance: old,
            height: 1,
            request: Request::Certificate
        }
    );
    assert_eq!(ask(&peer, old, &sync), Routed::Delivered);
    let mut credit = Peer::new(ServeLimits::default(), Instant::now());
    credit.tokens = -100;
    credit.refill(ServeLimits::default(), credit.at + Duration::from_secs(4));
    assert_eq!(
        credit.tokens,
        i128::from(ServeLimits::default().burst_bytes)
    );
    let slow = ServeLimits {
        bytes_per_sec: 1,
        ..ServeLimits::default()
    };
    credit.tokens = 0;
    for _ in 0..200 {
        credit.refill(slow, credit.at + Duration::from_millis(5));
    }
    assert_eq!(credit.tokens, 1);
}

struct Transport(mpsc::Sender<(PublicKey, Frame)>);
impl Net for Transport {
    fn send(&self, to: &PublicKey, msg: &Frame) -> SendOutcome {
        self.0.send((to.clone(), msg.clone())).unwrap();
        SendOutcome::Admitted
    }
}

#[test]
fn retired_worker_recovers_first_qc_and_signed_rows_without_restarting_a_driver() {
    crate::sumeragi::threads::sumeragi_thread_builder("historical-lane-test")
        .spawn(|| {
            let (mut inputs, old, _dir) = authority::tests::fixture();
            let remote = core_key(fixture_keys()[1].public_key()).unwrap();
            let ingress = Arc::new(SumeragiIngress::new(FrameCaps::TRANSPORT));
            let (tx, rx) = mpsc::channel();
            inputs.ingress = Some(ingress.clone());
            inputs.net = Arc::new(Transport(tx));
            let mut runner = LaneRunner::new(inputs).expect("read the global safety record");
            runner.history = spawn(&runner.inner).unwrap();
            let deadline = Instant::now() + Duration::from_secs(60);
            let send = |request: &Frame| {
                while ingress.deliver(&remote, request) != Routed::Delivered {
                    assert!(
                        Instant::now() < deadline,
                        "old instance never became readable"
                    );
                    thread::sleep(Duration::from_millis(20));
                }
            };
            send(&status(old));
            let next = || {
                let (to, msg) = rx.recv_timeout(Duration::from_secs(120)).unwrap();
                assert_eq!(to, remote);
                assert_eq!(msg.instance, old);
                WireMessage::decode(&msg.bytes, msg.bytes.len()).unwrap()
            };
            let WireMessage::Qc(qc) = next() else {
                panic!("expected the original commit")
            };
            assert_eq!(qc.height, 1);
            assert_eq!(qc.instance, old);
            let payload = frame(&WireMessage::PayloadRequest(PayloadRequest {
                instance: old,
                height: 1,
                block_hash: qc.block_hash,
            }))
            .unwrap();
            send(&payload);
            assert!(matches!(next(), WireMessage::PayloadManifest(_)));
            assert!(
                matches!(next(),WireMessage::PayloadChunk(row) if row.block_hash==qc.block_hash)
            );
            assert!(runner.instances().is_empty());
            runner.shutdown();
            assert_eq!(ingress.deliver(&remote, &payload), Routed::UnknownInstance);
        })
        .unwrap()
        .join()
        .unwrap();
}
