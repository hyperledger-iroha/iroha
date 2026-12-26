//! Exercise the public admission path using the actual first flight.
use super::*;
use iroha_crypto::soranet::pow;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};

const ENTRY: u8 = 1;

fn forbidden(_: RelayTarget) -> std::future::Ready<io::Result<DuplexStream>> {
    panic!("unverified request reached transit")
}

// Capture a well-formed ticket and hello without consuming either.
async fn flight(chain: &Arc<DirectoryChain>) -> (Vec<u8>, Vec<u8>) {
    let route = route(chain);
    let (client, mut peer) = duplex(32 * 1024);
    let attempt = route.establish(|_| async { Ok(client) });
    let capture = async move {
        assert_eq!(peer.read_u8().await.unwrap(), ENTRY);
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
async fn offer(relay: &ReadRelay, ticket: &[u8], hello: &[u8]) -> bool {
    offer_as(ENTRY, relay, ticket, hello).await
}
async fn offer_as(role: u8, relay: &ReadRelay, ticket: &[u8], hello: &[u8]) -> bool {
    let (mut client, inbound) = duplex(32 * 1024);
    client.write_u8(role).await.unwrap();
    for frame in [ticket, hello] {
        client.write_u16(frame.len() as u16).await.unwrap();
        client.write_all(frame).await.unwrap();
    }
    client.shutdown().await.unwrap();
    let result = relay
        .serve(inbound, forbidden, |_| async {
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
    let limits = limits(2, 2, 300_000);
    let open = |key: &RelayKeys| {
        let relay = ReadRelay::resume(key.ed25519.clone(), key.mldsa.clone(), &path, limits)?;
        relay.install(chain.clone()).map(|_| relay)
    };
    assert!(open(&keys[0]).is_err());
    let entry = keys[0].open(&path, limits).unwrap();
    assert!(!offer(&entry, &a.0, &a.1).await, "no directory installed");
    assert!(entry.install(chain.clone()).unwrap());
    assert!(open(&keys[0]).is_err());
    assert!(!offer(&entry, &a.0, &b.1).await);
    assert!(!offer(&entry, &a.0[..a.0.len() - 1], &a.1).await);
    assert!(!offer(&entry, &a.1, &a.1).await);
    let (left, right) = tokio::join!(offer(&entry, &a.0, &a.1), offer(&entry, &a.0, &a.1));
    assert_ne!(left, right);
    drop(entry);
    assert!(open(&keys[1]).is_err());
    let reopened = open(&keys[0]).unwrap();
    assert!(!offer(&reopened, &a.0, &a.1).await);
    assert!(offer(&reopened, &b.0, &b.1).await);
    let c = flight(&chain).await;
    assert!(!offer(&reopened, &c.0, &c.1).await);
    drop(reopened);
    std::fs::remove_file(&path).unwrap();
    assert!(open(&keys[0]).is_err());
}

// Publish a successor of `chain` within the same signed certificate windows.
pub(super) fn advance_directory(
    chain: &DirectoryChain,
    native: &mut NativeFinalityFixture,
    mut head: DirectoryHead,
    bytes: &[u8],
    edit: impl FnOnce(&mut DirectoryHead, &mut GuardDirectorySnapshotV2),
) -> (Arc<DirectoryChain>, DirectoryHead, Vec<u8>) {
    let mut snapshot =
        GuardDirectorySnapshotV2::authenticate_bytes_at(bytes, head.snapshot, now()).unwrap();
    snapshot.published_at_unix += 30;
    snapshot.valid_after_unix = snapshot.published_at_unix;
    head.previous = chain.commitment();
    head.epoch += 1;
    edit(&mut head, &mut snapshot);
    let bytes = snapshot.to_bytes().unwrap();
    head.snapshot = compute_snapshot_digest(&bytes);
    let approved = Approved::certify(native, &mut head);
    let next = DirectoryChain::from_finalized(approved.proof(native), head.clone(), &bytes, now())
        .unwrap();
    (Arc::new(next), head, bytes)
}

#[tokio::test]
async fn private_read_rotation_requires_ledger_retention_for_the_entire_approved_window() {
    let mut native = native();
    let (mut head, bytes, keys) = publication(now() - 120);
    // Keep the first record active through the two subsequent circuit attempts.
    head.policy.read_puzzle.min_ttl_secs = 119;
    let first = Approved::certify(&mut native, &mut head);
    let chain = Arc::new(
        DirectoryChain::from_finalized(first.proof(&native), head.clone(), &bytes, now()).unwrap(),
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("entry.nrt");
    let entry = keys[0].open(&path, limits(1, 2, 300_999)).unwrap();
    assert!(entry.install(chain.clone()).unwrap());
    let spent = flight(&chain).await;
    assert!(offer(&entry, &spent.0, &spent.1).await);

    let (longer, _, _) = advance_directory(&chain, &mut native, head, &bytes, |head, _| {
        head.policy.read_puzzle.max_future_skew_secs = 301;
    });
    let before = std::fs::read(&path).unwrap();
    // The approved directory still replaces the old one. A relay that cannot
    // honor it serves neither.
    let error = entry.install(longer.clone()).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    let stale = flight(&chain).await;
    assert!(!offer(&entry, &stale.0, &stale.1).await);
    let fresh = flight(&longer).await;
    assert!(!offer(&entry, &fresh.0, &fresh.1).await);
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(entry);

    // The same ticket now succeeds at the precise boundary. The prior
    // epoch's spent ticket still occupies the other ledger position.
    let entry = keys[0].open(&path, limits(1, 2, 301_000)).unwrap();
    assert!(entry.install(longer.clone()).unwrap());
    assert!(offer(&entry, &fresh.0, &fresh.1).await);
    let extra = flight(&longer).await;
    assert!(!offer(&entry, &extra.0, &extra.1).await);
}

#[tokio::test]
async fn a_rotation_overlaps_exactly_one_preceding_directory() {
    let mut native = native();
    let (mut head, bytes, keys) = publication(now() - 300);
    let approved = Approved::certify(&mut native, &mut head);
    let first = Arc::new(
        DirectoryChain::from_finalized(approved.proof(&native), head.clone(), &bytes, now())
            .unwrap(),
    );
    let (_root, nodes) = relays(&keys, &first);
    let entry = &nodes[0];
    let old = [flight(&first).await, flight(&first).await];
    let (second, head, bytes) = advance_directory(&first, &mut native, head, &bytes, |_, _| {});
    assert!(second.succeeds(&first) && !first.succeeds(&second));
    assert!(!second.succeeds(&second));
    assert!(entry.install(second.clone()).unwrap());
    assert!(offer(entry, &old[0].0, &old[0].1).await);
    let new = flight(&second).await;
    assert!(offer(entry, &new.0, &new.1).await);
    assert!(!offer(entry, &new.0, &new.1).await);

    // Rollback leaves both generations in place. A second rotation retires the
    // first, and a skipped publication leaves no overlap at all.
    assert!(entry.install(first.clone()).is_err());
    let (third, head, bytes) = advance_directory(&second, &mut native, head, &bytes, |_, _| {});
    let current = [flight(&second).await, flight(&second).await];
    assert!(entry.install(third.clone()).unwrap());
    assert!(!offer(entry, &old[1].0, &old[1].1).await);
    assert!(offer(entry, &current[0].0, &current[0].1).await);
    let (fourth, head, bytes) = advance_directory(&third, &mut native, head, &bytes, |_, _| {});
    let (fifth, _, _) = advance_directory(&fourth, &mut native, head, &bytes, |_, _| {});
    let last = flight(&third).await;
    assert!(entry.install(fifth).unwrap());
    for stale in [&current[1], &last] {
        assert!(!offer(entry, &stale.0, &stale.1).await);
    }
    entry.suspend();
    let stopped = flight(&fourth).await;
    assert!(!offer(entry, &stopped.0, &stopped.1).await);
}

#[tokio::test]
async fn a_withdrawn_issuer_relay_or_key_ends_the_overlap_and_live_circuits() {
    for withdrawal in ["none", "reissued", "issuer", "relay", "key", "tls"] {
        let mut native = native();
        let (mut head, bytes, keys) = publication(now() - 120);
        let approved = Approved::certify(&mut native, &mut head);
        let first = Arc::new(
            DirectoryChain::from_finalized(approved.proof(&native), head.clone(), &bytes, now())
                .unwrap(),
        );
        let (_root, nodes) = relays(&keys, &first);
        let entry = &nodes[0];
        let relay = *entry.id();
        let waiting = flight(&first).await;
        let (second, _, _) =
            advance_directory(&first, &mut native, head, &bytes, |head, snapshot| {
                if withdrawal == "relay" {
                    head.policy.relays.retain(|row| row.relay != relay);
                    snapshot.relays.retain(|entry| {
                        let bundle =
                            RelayCertificateBundleV2::from_cbor(&entry.certificate).unwrap();
                        bundle.certificate.relay_id != relay
                    });
                } else if withdrawal != "none" {
                    let issuer = Issuer::new(if withdrawal == "issuer" { 12 } else { 11 });
                    reissue_all(snapshot, &issuer, |certificate| {
                        if certificate.relay_id == relay && withdrawal == "key" {
                            let other = RelayKeys::new(90).mldsa;
                            certificate.identity_mldsa65 =
                                other.public_key().try_to_bytes().unwrap().1.to_vec();
                        }
                        if certificate.relay_id == relay && withdrawal == "tls" {
                            certificate.endpoints[0].tls_spki_sha256 = [99; 32];
                        }
                    });
                }
            });
        // One circuit is waiting for its next hop when the rotation arrives.
        let (mut client, inbound) = duplex(32 * 1024);
        client.write_u8(ENTRY).await.unwrap();
        let live = flight(&first).await;
        for frame in [&live.0, &live.1] {
            client.write_u16(frame.len() as u16).await.unwrap();
            client.write_all(frame).await.unwrap();
        }
        let mut circuit = Box::pin(entry.serve(inbound, forbidden, |_| async { panic!() }));
        let answered = client.read_u16();
        tokio::select! {
            result = &mut circuit => panic!("{result:?}"),
            length = answered => assert!(length.unwrap() > 0),
        }
        let installed = entry.install(second);
        match withdrawal {
            "none" | "reissued" | "issuer" | "tls" => assert!(installed.unwrap()),
            "relay" => assert!(!installed.unwrap()),
            _ => assert_eq!(
                installed.unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            ),
        }
        let kept = matches!(withdrawal, "none" | "reissued");
        let ended = tokio::time::timeout(Duration::from_millis(200), &mut circuit).await;
        assert_eq!(ended.is_err(), kept, "{withdrawal}");
        drop(circuit);
        assert_eq!(
            offer(entry, &waiting.0, &waiting.1).await,
            kept,
            "{withdrawal}"
        );
    }
}

// Certify every relay again after editing its certificate.
fn reissue_all(
    snapshot: &mut GuardDirectorySnapshotV2,
    issuer: &Issuer,
    edit: impl Fn(&mut RelayCertificateV2),
) {
    snapshot.issuers = vec![issuer.record()];
    for relay in &mut snapshot.relays {
        let mut certificate = RelayCertificateBundleV2::from_cbor(&relay.certificate)
            .unwrap()
            .certificate;
        edit(&mut certificate);
        relay.certificate = issuer.issue(certificate);
    }
}

#[tokio::test]
async fn a_multi_role_relay_serves_only_the_role_the_client_named() {
    let (head, bytes, keys) = publication_with_endpoints(now() - 60, |index, cert| {
        cert.roles.middle = index != 3;
    });
    let chain = install(head, &bytes);
    let (_root, nodes) = relays(&keys, &chain);
    let (ticket, hello) = flight(&chain).await;
    // Relabelling the flight contradicts the role committed by its hello.
    assert!(!offer_as(2, &nodes[0], &ticket, &hello).await);
    // The relay is not an exit, and other bytes name no role.
    for role in [4, 0, 3, 255] {
        assert!(!offer_as(role, &nodes[0], &ticket, &hello).await);
    }
    assert!(offer(&nodes[0], &ticket, &hello).await);
}

#[tokio::test(start_paused = true)]
async fn private_read_stale_plan_is_refused_before_dial_and_the_new_one_reads() {
    let _stopped = stop_clock();
    let mut native = native();
    let (mut head, bytes, keys) = publication(now() - 120);
    let first = Approved::certify(&mut native, &mut head);
    let chain = Arc::new(
        DirectoryChain::from_finalized(first.proof(&native), head.clone(), &bytes, now()).unwrap(),
    );
    let (_root, nodes) = relays(&keys, &chain);
    let stale = plan(&chain).unwrap();
    let old_route = stale.planned_routes()[0].id;
    let (chain, _, _) = advance_directory(&chain, &mut native, head, &bytes, |_, _| {});
    assert!(ReadRoute::new(&chain, &stale, old_route).is_err());
    for node in &nodes {
        assert!(node.install(chain.clone()).unwrap());
    }

    // The same relay handles must admit a newly planned, authenticated read.
    let payload = b"public after rotation".to_vec();
    let car = sorafs_car::CarBuildPlan::single_file(&payload).unwrap();
    let manifest = crate::generated_gateway_tests::payload_manifest(&payload, &car);
    let id = *manifest.digest().unwrap().as_bytes();
    let encoded = manifest.encode().unwrap();
    let source = PublicReadSource::new(id, encoded.clone(), &car, payload).unwrap();
    let (client, entry) = duplex(4096);
    let (ab, middle) = duplex(4096);
    let (bc, exit) = duplex(4096);
    let route = route(&chain);
    let read = async {
        route
            .establish(|_| async { Ok(client) })
            .await?
            .read(ReadItem::Manifest(id))
            .await
    };
    let no_read = |_| async { panic!("transit relay received content request") };
    let a = nodes[0].serve(entry, |_| async { Ok(ab) }, no_read);
    let b = nodes[1].serve(middle, |_| async { Ok(bc) }, no_read);
    let c = nodes[2].serve(exit, forbidden, |request| {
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
    let (_dir, nodes) = relays(&keys, &chain);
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
    assert!(!offer(&nodes[0], &other.to_bytes(), &hello).await);
    assert!(offer(&nodes[0], &read_ticket, &hello).await);
}

#[tokio::test]
async fn private_read_proof_search_respects_the_fetch_deadline_before_any_dial() {
    let (mut head, bytes, _) = publication(now() - 60);
    // The most expensive search any directory may approve.
    head.policy.read_puzzle.memory_kib = 64 * 1024;
    head.policy.read_puzzle.time_cost = 2;
    head.policy.read_puzzle.difficulty = 6;
    let chain = install(head, &bytes);
    let route = route(&chain);
    let mut config = crate::OrchestratorConfig::default()
        .with_transport_policy(crate::TransportPolicy::SoranetStrict);
    config.fetch.session_timeout = Duration::from_millis(25);
    let car = sorafs_car::CarBuildPlan::single_file(b"deadline").unwrap();
    let route = || Ok(route.clone());
    let result = fetch_private(route, &config, &car, [1; 32], forbidden).await;
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
}

#[tokio::test]
async fn private_read_admission_limits_waiting_streams_and_returns_capacity_on_cancel() {
    let (head, bytes, keys) = publication(now() - 60);
    let chain = install(head, &bytes);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("entry.nrt");
    let entry = keys[0].open(&path, limits(1, 1, 300_000)).unwrap();
    assert!(entry.install(chain.clone()).unwrap());
    {
        let (_slow, waiting) = duplex(4096);
        let mut held = Box::pin(entry.serve(waiting, forbidden, |_| async { panic!() }));
        tokio::select! {
            biased;
            _ = &mut held => panic!("incomplete admission returned"),
            () = std::future::ready(()) => {}
        }
        let (_, extra) = duplex(4096);
        let err = entry
            .serve(extra, forbidden, |_| async { panic!() })
            .await
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
    }
    let (ticket, hello) = flight(&chain).await;
    assert!(offer(&entry, &ticket, &hello).await);
}

// The clock stands still while puzzles are solved. On a busy machine that work would otherwise
// outlast the time that a guard gives to a silent client.
#[tokio::test(start_paused = true)]
async fn silent_clients_of_one_guard_occupy_nothing_at_the_middle_relay() {
    const SHARE: usize = 8;
    let (head, bytes, keys) = publication(now() - 60);
    let chain = install(head, &bytes);
    let (dir, mut nodes) = relays(&keys, &chain);
    let path = dir.path().canonicalize().unwrap().join("guard.nrt");
    let guard = keys[0].open(&path, limits(2 * SHARE, 64, 300_000)).unwrap();
    assert!(guard.install(chain.clone()).unwrap());
    nodes[0] = guard;
    // The connections that the middle relay grants to this guard.
    let share = tokio::sync::Semaphore::new(SHARE);
    let route = route(&chain);

    let stopped = stop_clock();
    // Some name only the next relay, others stop inside the flight for it.
    let mut silent = futures::stream::FuturesUnordered::new();
    let mut clients = Vec::new();
    for index in 0..SHARE {
        let (client, inbound) = duplex(32 * 1024);
        let mut serving = Box::pin(nodes[0].serve(
            inbound,
            |_| {
                let slot = share.try_acquire().expect("one slot for each client");
                async move {
                    let _slot = slot;
                    std::future::pending::<io::Result<DuplexStream>>().await
                }
            },
            |_| async { panic!("a guard received a content request") },
        ));
        let sent = [2, 0, pow::TICKET_LEN as u8, 7];
        let sent = &sent[..index % (sent.len() + 1)];
        clients.push(tokio::select! {
            client = route.stall_at_entry(client, sent) => client.unwrap(),
            result = &mut serving => panic!("the circuit ended early: {result:?}"),
        });
        silent.push(serving);
    }

    let payload = b"public object".to_vec();
    let (_, id, source) = object(&payload);
    let (client, entry) = duplex(4096);
    let (ab, middle) = duplex(4096);
    let (bc, exit) = duplex(4096);
    let read = async {
        // Let the guard act on everything that the silent clients have sent.
        drop(stopped);
        let short = std::time::Duration::from_millis(200);
        tokio::time::sleep(short).await;
        assert_eq!(
            share.available_permits(),
            SHARE,
            "a silent client was dialed"
        );
        let _stopped = stop_clock();
        route
            .establish(|_| async { Ok(client) })
            .await?
            .read(ReadItem::Manifest(id))
            .await
    };
    let no_read = |_| async { panic!("transit relay received content request") };
    let a = nodes[0].serve(
        entry,
        |_| std::future::ready(share.try_acquire().map(|_| ab).map_err(io::Error::other)),
        no_read,
    );
    let b = nodes[1].serve(middle, |_| async { Ok(bc) }, no_read);
    let c = nodes[2].serve(exit, forbidden, |request| {
        std::future::ready(source.read(request))
    });
    tokio::select! {
        result = async { tokio::try_join!(read, a, b, c) } => assert!(!result.unwrap().0.is_empty()),
        Some(ended) = futures::StreamExt::next(&mut silent) => panic!("a silent circuit ended: {ended:?}"),
    }
    assert_eq!(clients.len(), SHARE);
}

#[tokio::test(start_paused = true)]
async fn a_paid_ticket_is_reported_before_the_client_sends_more() {
    let _stopped = stop_clock();
    let (head, bytes, keys) = publication(now() - 60);
    let chain = install(head, &bytes);
    let (_root, nodes) = relays(&keys, &chain);
    let (client, inbound) = duplex(32 * 1024);
    let (paid, accepted) = tokio::sync::oneshot::channel();
    let serving = nodes[0].serve_with(
        inbound,
        |role| paid.send(role).unwrap(),
        forbidden,
        |_| async { panic!("a guard received a content request") },
    );
    let route = route(&chain);
    tokio::select! {
        (client, role) = async { tokio::join!(route.stall_at_entry(client, &[]), accepted) } => {
            assert!(client.is_ok());
            assert_eq!(role.unwrap(), crate::soranet::circuit::Hop::Entry);
        }
        result = serving => panic!("the circuit ended early: {result:?}"),
    }
    // An unpaid flight is never reported.
    let (ticket, hello) = flight(&chain).await;
    let (mut client, inbound) = duplex(32 * 1024);
    client.write_u8(ENTRY).await.unwrap();
    for frame in [&vec![0x5a; ticket.len()], &hello] {
        client.write_u16(frame.len() as u16).await.unwrap();
        client.write_all(frame).await.unwrap();
    }
    let refused = nodes[0]
        .serve_with(
            inbound,
            |_| panic!("an invalid ticket was accepted"),
            forbidden,
            |_| async { panic!("a guard received a content request") },
        )
        .await;
    assert!(refused.is_err());
}

#[tokio::test]
async fn a_solved_ticket_waits_for_a_busy_verifier() {
    let (head, bytes, keys) = publication(now() - 60);
    let chain = install(head, &bytes);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("entry.nrt");
    let mut limits = limits(4, 8, 300_000);
    limits.verifications = NonZeroUsize::MIN;
    let entry = keys[0].open(&path, limits).unwrap();
    assert!(entry.install(chain.clone()).unwrap());
    let (first, second) = (flight(&chain).await, flight(&chain).await);

    let busy = entry.occupy_verifiers();
    let mut waiting = Box::pin(offer(&entry, &first.0, &first.1));
    let short = std::time::Duration::from_millis(200);
    assert!(
        tokio::time::timeout(short, &mut waiting).await.is_err(),
        "a busy verifier refused a solved ticket"
    );
    // A caller that gives up while waiting has not spent its ticket.
    let mut abandoned = Box::pin(offer(&entry, &second.0, &second.1));
    assert!(tokio::time::timeout(short, &mut abandoned).await.is_err());
    drop(abandoned);
    drop(busy);
    assert!(waiting.await);
    assert!(offer(&entry, &second.0, &second.1).await);
    assert!(!offer(&entry, &second.0, &second.1).await, "already spent");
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
