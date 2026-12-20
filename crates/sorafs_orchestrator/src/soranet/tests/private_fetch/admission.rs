//! Exercise the public admission path using the actual first flight.
use super::*;
use iroha_crypto::soranet::pow;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};

fn forbidden(_: RelayTarget) -> std::future::Ready<io::Result<DuplexStream>> {
    panic!("unverified request reached transit")
}

// Capture a well-formed ticket and hello without consuming either.
async fn flight(chain: &DirectoryChain) -> (Vec<u8>, Vec<u8>) {
    let manager = plan(chain).unwrap();
    let route = manager.planned_routes()[0].id;
    let (client, mut peer) = duplex(32 * 1024);
    let attempt = chain.establish(&manager, route, |_| async { Ok(client) });
    let capture = async move {
        assert_eq!(peer.read_u16().await.unwrap() as usize, pow::TICKET_LEN);
        let mut ticket = vec![0; pow::TICKET_LEN];
        peer.read_exact(&mut ticket).await.unwrap();
        let mut hello = vec![0; peer.read_u16().await.unwrap() as usize];
        peer.read_exact(&mut hello).await.unwrap();
        (ticket, hello)
    };
    let (result, captured) = tokio::join!(attempt, capture);
    assert!(result.is_err());
    captured
}

// End the upstream direction immediately after the hello. Only an admitted
// request can receive a signed response. No next-hop ID is supplied.
async fn offer(chain: &DirectoryChain, relay: &ReadRelay<'_>, ticket: &[u8], hello: &[u8]) -> bool {
    let (mut client, inbound) = duplex(32 * 1024);
    for frame in [ticket, hello] {
        client.write_u16(frame.len() as u16).await.unwrap();
        client.write_all(frame).await.unwrap();
    }
    client.shutdown().await.unwrap();
    let result = chain
        .serve_hop(Hop::Entry, relay, inbound, forbidden, |_| async {
            panic!("unverified request reached exit")
        })
        .await;
    assert!(result.is_err());
    let mut response = Vec::new();
    client.read_to_end(&mut response).await.unwrap();
    if response.is_empty() {
        return false;
    }
    assert!(response.len() > 2);
    assert_eq!(
        u16::from_be_bytes(response[..2].try_into().unwrap()) as usize,
        response.len() - 2
    );
    true
}

#[tokio::test]
async fn private_read_admission_binds_hello_and_rejects_spent_tickets_after_restart() {
    let (head, bytes, keys) = publication(now() - 60);
    let chain = install(head, &bytes);
    let (a, b) = tokio::join!(flight(&chain), flight(&chain));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("entry.nrt");
    let limits = ReplayLedgerLimits::new(2, 300_000).unwrap();
    let streams = NonZeroUsize::new(2).unwrap();
    let open = || ReadRelay::resume(&keys[0], &path, limits, streams);
    assert!(open().is_err());
    let entry = ReadRelay::create(&keys[0], &path, limits, streams).unwrap();
    assert!(open().is_err());
    assert!(!offer(&chain, &entry, &a.0, &b.1).await);
    assert!(!offer(&chain, &entry, &a.0[..a.0.len() - 1], &a.1).await);
    assert!(!offer(&chain, &entry, &a.1, &a.1).await);
    let (left, right) = tokio::join!(
        offer(&chain, &entry, &a.0, &a.1),
        offer(&chain, &entry, &a.0, &a.1)
    );
    assert_ne!(left, right);
    drop(entry);
    assert!(ReadRelay::resume(&keys[1], &path, limits, streams).is_err());
    let reopened = open().unwrap();
    assert!(!offer(&chain, &reopened, &a.0, &a.1).await);
    assert!(offer(&chain, &reopened, &b.0, &b.1).await);
    let c = flight(&chain).await;
    assert!(!offer(&chain, &reopened, &c.0, &c.1).await);
    drop(reopened);
    std::fs::remove_file(&path).unwrap();
    assert!(open().is_err());
}

// Publish a successor within the same signed certificate windows.
fn advance_directory(
    chain: &mut DirectoryChain,
    native: &mut NativeFinalityFixture,
    mut head: DirectoryHead,
    bytes: &[u8],
) {
    let mut snapshot =
        GuardDirectorySnapshotV2::authenticate_bytes_at(bytes, head.snapshot, now()).unwrap();
    snapshot.published_at_unix += 30;
    snapshot.valid_after_unix = snapshot.published_at_unix;
    let successor = snapshot.to_bytes().unwrap();
    head.previous = chain.commitment();
    head.epoch += 1;
    head.snapshot = compute_snapshot_digest(&successor);
    let approved = Approved::certify(native, &mut head);
    chain
        .advance(approved.proof(native), head, &successor, now())
        .unwrap();
}

#[tokio::test]
async fn private_read_rotation_requires_ledger_retention_for_the_entire_approved_window() {
    use futures::FutureExt as _;

    let mut native = native();
    let (mut head, bytes, keys) = publication(now() - 120);
    // Keep the first record active through the two subsequent circuit attempts.
    head.policy.read_puzzle.min_ttl_secs = 120;
    let first = Approved::certify(&mut native, &mut head);
    let mut chain =
        DirectoryChain::from_finalized(first.proof(&native), head.clone(), &bytes, now()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("entry.nrt");
    let streams = NonZeroUsize::MIN;
    let limits = ReplayLedgerLimits::new(2, 300_999).unwrap();
    let entry = ReadRelay::create(&keys[0], &path, limits, streams).unwrap();
    let spent = flight(&chain).await;
    assert!(offer(&chain, &entry, &spent.0, &spent.1).await);

    head.policy.read_puzzle.max_future_skew_secs = 301;
    advance_directory(&mut chain, &mut native, head, &bytes);
    let before = std::fs::read(&path).unwrap();
    // Even a silent peer must be refused immediately, without occupying
    // the only stream slot for the duration of a handshake.
    let (_silent, inbound) = duplex(4096);
    let error = chain
        .serve_hop(Hop::Entry, &entry, inbound, forbidden, |_| async {
            panic!()
        })
        .now_or_never()
        .expect("undersized ledger must fail before reading")
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    let fresh = flight(&chain).await;
    assert!(!offer(&chain, &entry, &fresh.0, &fresh.1).await);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(entry);

    // The same ticket now succeeds at the precise boundary. The prior
    // epoch's spent ticket still occupies the other ledger position.
    let limits = ReplayLedgerLimits::new(2, 301_000).unwrap();
    let entry = ReadRelay::resume(&keys[0], &path, limits, streams).unwrap();
    assert!(offer(&chain, &entry, &fresh.0, &fresh.1).await);
    let extra = flight(&chain).await;
    assert!(!offer(&chain, &entry, &extra.0, &extra.1).await);
}

#[tokio::test]
async fn private_read_rotation_rejects_unspent_admission_and_stale_plan_before_dial() {
    use iroha_crypto::soranet::puzzle::{self, ChallengeBinding};

    let mut native = native();
    let (mut head, bytes, keys) = publication(now() - 120);
    let first = Approved::certify(&mut native, &mut head);
    let mut chain =
        DirectoryChain::from_finalized(first.proof(&native), head.clone(), &bytes, now()).unwrap();
    let (root, nodes) = relays(&keys);
    let stale = plan(&chain).unwrap();
    let old_route = stale.planned_routes()[0].id;
    let policy = chain.read_puzzle().unwrap();
    let (ticket, hello) = flight(&chain).await;

    advance_directory(&mut chain, &mut native, head, &bytes);
    assert_eq!(chain.read_puzzle().unwrap(), policy);
    assert!(chain.establish(&stale, old_route, forbidden).await.is_err());
    let ledger = root.path().join("relay-0.nrt");
    let before = std::fs::read(&ledger).unwrap();
    assert!(!offer(&chain, &nodes[0], &ticket, &hello).await);
    assert!(std::fs::read(&ledger).unwrap() == before);

    // The original proof still satisfies the successor's cost and lifetime
    // checks. The hello commits to the superseded directory head.
    let entry = chain
        .directory()
        .entries()
        .iter()
        .find(|r| r.roles.entry)
        .unwrap();
    let transcript = blake3::derive_key(
        "iroha.soranet.private.read.admission.v1",
        &pow::derive_admission_transcript(&hello),
    );
    let binding = ChallengeBinding::new(
        &entry.certificate().unwrap().certificate.descriptor_commit,
        &entry.relay_id,
        &transcript,
    );
    puzzle::verify(&pow::Ticket::parse(&ticket).unwrap(), &binding, &policy).unwrap();

    // The same relay handles must admit a newly planned, authenticated read.
    let manager = plan(&chain).unwrap();
    let route = manager.planned_routes()[0].id;
    let payload = b"public after rotation".to_vec();
    let car = sorafs_car::CarBuildPlan::single_file(&payload).unwrap();
    let manifest = crate::generated_gateway_tests::payload_manifest(&payload, &car);
    let id = *manifest.digest().unwrap().as_bytes();
    let encoded = manifest.encode().unwrap();
    let source = PublicReadSource::new(id, encoded.clone(), &car, payload).unwrap();
    let (client, entry) = duplex(4096);
    let (ab, middle) = duplex(4096);
    let (bc, exit) = duplex(4096);
    let read = async {
        chain
            .establish(&manager, route, |_| async { Ok(client) })
            .await?
            .read(ReadRequest::Manifest(id))
            .await
    };
    let no_read = |_| async { panic!("transit relay received content request") };
    let a = chain.serve_hop(Hop::Entry, &nodes[0], entry, |_| async { Ok(ab) }, no_read);
    let b = chain.serve_hop(
        Hop::Middle,
        &nodes[1],
        middle,
        |_| async { Ok(bc) },
        no_read,
    );
    let c = chain.serve_hop(Hop::Exit, &nodes[2], exit, forbidden, |request| {
        std::future::ready(source.read(request))
    });
    let (received, (), (), ()) = tokio::try_join!(read, a, b, c).unwrap();
    assert_eq!(received, encoded);
}

#[tokio::test]
async fn private_read_and_general_relay_cannot_redeem_each_others_tickets() {
    use iroha_crypto::soranet::puzzle::{self, ChallengeBinding};

    let (head, bytes, keys) = publication(now() - 60);
    let chain = install(head, &bytes);
    let (_dir, nodes) = relays(&keys);
    let (read_ticket, hello) = flight(&chain).await;
    let entry = chain
        .directory()
        .entries()
        .iter()
        .find(|r| r.roles.entry)
        .unwrap();
    let descriptor = entry.certificate().unwrap().certificate.descriptor_commit;
    let generic = pow::derive_admission_transcript(&hello);
    let binding = ChallengeBinding::new(&descriptor, &entry.relay_id, &generic);
    let policy = chain.read_puzzle().unwrap();
    assert!(
        puzzle::verify(
            &pow::Ticket::parse(&read_ticket).unwrap(),
            &binding,
            &policy
        )
        .is_err()
    );
    let other =
        puzzle::mint_ticket(&policy, &binding, Duration::from_secs(60), &mut SysRng).unwrap();
    puzzle::verify(&other, &binding, &policy).unwrap();
    assert!(!offer(&chain, &nodes[0], &other.to_bytes(), &hello).await);
    assert!(offer(&chain, &nodes[0], &read_ticket, &hello).await);
}

#[tokio::test]
async fn private_read_proof_search_respects_the_fetch_deadline_before_any_dial() {
    let (mut head, bytes, _) = publication(now() - 60);
    head.policy.read_puzzle.difficulty = iroha_crypto::soranet::puzzle::MAX_DIFFICULTY;
    let chain = install(head, &bytes);
    let manager = plan(&chain).unwrap();
    let mut config = crate::OrchestratorConfig::default()
        .with_transport_policy(crate::TransportPolicy::SoranetStrict);
    config.fetch.session_timeout = Duration::from_millis(25);
    let car = sorafs_car::CarBuildPlan::single_file(b"deadline").unwrap();
    let result = chain
        .fetch_private(
            &manager,
            manager.planned_routes()[0].id,
            &config,
            &car,
            [1; 32],
            forbidden,
        )
        .await;
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
}

#[tokio::test]
async fn private_read_admission_limits_waiting_streams_and_returns_capacity_on_cancel() {
    let (head, bytes, keys) = publication(now() - 60);
    let chain = install(head, &bytes);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("entry.nrt");
    let limits = ReplayLedgerLimits::new(1, 300_000).unwrap();
    let entry = ReadRelay::create(&keys[0], &path, limits, NonZeroUsize::MIN).unwrap();
    {
        let (_slow, waiting) = duplex(4096);
        let mut held =
            Box::pin(
                chain.serve_hop(Hop::Entry, &entry, waiting, forbidden, |_| async {
                    panic!()
                }),
            );
        tokio::select! {
            biased;
            _ = &mut held => panic!("incomplete admission returned"),
            () = std::future::ready(()) => {}
        }
        let (_, extra) = duplex(4096);
        let err = chain
            .serve_hop(Hop::Entry, &entry, extra, forbidden, |_| async { panic!() })
            .await
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
    }
    let (ticket, hello) = flight(&chain).await;
    assert!(offer(&chain, &entry, &ticket, &hello).await);
}

#[test]
fn private_read_puzzle_costs_are_mandatory_and_committed() {
    let (mut head, _, _) = publication(now() - 30);
    let digest = head.commitment().unwrap();
    head.policy.read_puzzle.difficulty += 1;
    assert_ne!(head.commitment().unwrap(), digest);
    let valid = head.policy.read_puzzle;
    for invalid in [
        ReadPuzzle {
            difficulty: 0,
            ..valid
        },
        ReadPuzzle {
            memory_kib: 0,
            ..valid
        },
        ReadPuzzle {
            time_cost: 0,
            ..valid
        },
        ReadPuzzle { lanes: 0, ..valid },
        ReadPuzzle {
            max_future_skew_secs: valid.min_ttl_secs,
            ..valid
        },
    ] {
        head.policy.read_puzzle = invalid;
        assert!(head.commitment().is_err());
    }
}
