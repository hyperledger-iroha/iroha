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
