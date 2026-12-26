//! Authenticated directory continuity and three independent relay endpoints.
mod admission;
mod quic;
mod reader;
use super::*;
use crate::soranet::circuit::{
    PublicReadSource, ReadItem, ReadPuzzle, ReadRelay, ReadRelayLimits, ReadRequest, ReadRoute,
    RelayTarget, fetch_private,
};
use iroha_crypto::soranet::replay::ReplayLedgerLimits;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    parameter::{Parameter, Parameters},
    sumeragi_finality::{
        VerifiedSumeragiBlock, VerifiedWorldStateSnapshotV1, WorldStateElementKindV1,
        WorldStateSnapshotEntryV1, WorldStateSnapshotV1, ironwood_world_schema_v1,
        native_world_schema_family_v1, test_fixtures::NativeFinalityFixture,
        world_state_value_hash_v1,
    },
};
use std::{
    io,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}
struct Issuer {
    ed25519: SigningKey,
    mldsa: soranet_pq::MlDsaKeyPair,
}
impl Issuer {
    fn new(seed: u8) -> Self {
        Self {
            ed25519: SigningKey::from_bytes(&[seed; 32]),
            mldsa: soranet_pq::generate_mldsa_keypair_from_seed(
                MlDsaSuite::MlDsa65,
                soranet_pq::HedgedRngSeed::from_entropy([seed; 32]),
                b"directory-issuer",
            )
            .unwrap(),
        }
    }
    fn record(&self) -> GuardDirectoryIssuerV1 {
        let ed25519_public = self.ed25519.verifying_key().to_bytes();
        let mldsa65_public = self.mldsa.public_key().to_vec();
        GuardDirectoryIssuerV1 {
            fingerprint: compute_issuer_fingerprint(&ed25519_public, &mldsa65_public).unwrap(),
            ed25519_public,
            mldsa65_public,
        }
    }
    fn issue(&self, mut certificate: RelayCertificateV2) -> Vec<u8> {
        certificate.issuer_fingerprint = self.record().fingerprint;
        certificate
            .issue(&self.ed25519, self.mldsa.secret_key())
            .unwrap()
            .try_to_cbor()
            .unwrap()
    }
}
struct RelayKeys {
    ed25519: Arc<KeyPair>,
    mldsa: Arc<KeyPair>,
}
impl RelayKeys {
    fn new(seed: u8) -> Self {
        Self {
            ed25519: Arc::new(KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)),
            mldsa: Arc::new(KeyPair::from_seed(vec![seed + 4; 32], Algorithm::MlDsa)),
        }
    }
    fn open(&self, path: &std::path::Path, limits: ReadRelayLimits) -> io::Result<ReadRelay> {
        let open = if path.exists() {
            ReadRelay::resume
        } else {
            ReadRelay::create
        };
        open(self.ed25519.clone(), self.mldsa.clone(), path, limits)
    }
}
fn limits(streams: usize, entries: usize, ttl_ms: u64) -> ReadRelayLimits {
    ReadRelayLimits {
        streams: NonZeroUsize::new(streams).unwrap(),
        verifications: NonZeroUsize::new(2).unwrap(),
        ledger: ReplayLedgerLimits::new(entries, ttl_ms).unwrap(),
    }
}
/// Stop the paused clock of a test until the result is dropped.
///
/// A paused clock jumps to the next time limit as soon as its runtime has nothing to do. That also
/// happens while a client waits for the permit to solve a puzzle, which all clients of a process
/// share, so another test can hold it. A relay that already waits for this client would give up.
fn stop_clock() -> std::sync::mpsc::Sender<()> {
    let (stopped, running) = std::sync::mpsc::channel();
    // Tokio stops a paused clock while blocking work runs.
    tokio::task::spawn_blocking(move || running.recv());
    stopped
}

#[tokio::test(start_paused = true)]
async fn a_stopped_clock_waits_for_work_outside_the_runtime() {
    let _stopped = stop_clock();
    let (done, work) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(50));
        done.send(())
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), work)
        .await
        .expect("no time has passed")
        .expect("the work is done");
}

fn publication(start: i64) -> (DirectoryHead, Vec<u8>, Vec<RelayKeys>) {
    publication_with_endpoints(start, |_, _| {})
}
fn publication_with_endpoints(
    start: i64,
    mut configure: impl FnMut(u8, &mut RelayCertificateV2),
) -> (DirectoryHead, Vec<u8>, Vec<RelayKeys>) {
    let issuer = Issuer::new(11);
    let (mut snapshot, template) = build_directory_snapshot([1; 32]);
    snapshot.published_at_unix = start;
    snapshot.valid_after_unix = start;
    snapshot.valid_until_unix = start + 3600;
    snapshot.issuers = vec![issuer.record()];
    snapshot.relays.clear();
    let mut keys = Vec::new();
    let mut relays = Vec::new();
    let asset = asset_definition("xor");
    for i in 1..=3u8 {
        let key = RelayKeys::new(i);
        let relay = key
            .ed25519
            .public_key()
            .try_to_bytes()
            .unwrap()
            .1
            .try_into()
            .unwrap();
        let mut cert = template.certificate.clone();
        cert.relay_id = relay;
        cert.identity_ed25519 = relay;
        cert.identity_mldsa65 = key.mldsa.public_key().try_to_bytes().unwrap().1.to_vec();
        cert.descriptor_commit = [i; 32];
        cert.roles = RelayRolesV2 {
            entry: i == 1,
            middle: i == 2,
            exit: i == 3,
        };
        cert.published_at = start;
        cert.valid_after = start;
        cert.valid_until = start + 3600;
        cert.endpoints[0].quic_multiaddr = format!("/dns/relay{i}.example/udp/443/quic");
        cert.endpoints[0].tls_server_name = format!("relay{i}.example");
        cert.endpoints[0].tls_spki_sha256 = [i; 32];
        configure(i, &mut cert);
        let certificate = issuer.issue(cert);
        keys.push(key);
        snapshot
            .relays
            .push(GuardDirectoryRelayEntryV2 { certificate });
        relays.push(RelayTopology {
            relay,
            operator: [i; 32],
            hosting: [i + 3; 32],
            asn: 1234 + u32::from(i),
            bond: (i == 3).then(|| bond_entry(relay, "20", &asset, true)),
        });
    }
    relays.sort_by_key(|r| r.relay);
    let bytes = snapshot.to_bytes().unwrap();
    let head = DirectoryHead {
        network: [42; 32],
        epoch: 1,
        previous: [0; 32],
        snapshot: compute_snapshot_digest(&bytes),
        policy: DirectoryPolicy {
            read_puzzle: ReadPuzzle {
                memory_kib: iroha_crypto::soranet::puzzle::MIN_MEMORY_KIB,
                time_cost: 1,
                lanes: 1,
                difficulty: 1,
                min_ttl_secs: 30,
                max_future_skew_secs: 300,
            },
            bonds: bond_policy("10", &asset),
            relays,
        },
    };
    (head, bytes, keys)
}
struct Approved {
    schema: iroha_crypto::Hash,
    parameters: Parameters,
    snapshot: WorldStateSnapshotV1,
    tip: VerifiedSumeragiBlock,
    world: VerifiedWorldStateSnapshotV1,
}
impl Approved {
    fn certify(native: &mut NativeFinalityFixture, head: &mut DirectoryHead) -> Self {
        Self::certify_under(native, head, ironwood_world_schema_v1())
    }
    fn certify_under(
        native: &mut NativeFinalityFixture,
        head: &mut DirectoryHead,
        schema: iroha_crypto::Hash,
    ) -> Self {
        head.network = *native.network_id().as_bytes();
        let mut parameters = Parameters::default();
        parameters.set_parameter(Parameter::Custom(head.parameter().unwrap()));
        let snapshot = WorldStateSnapshotV1 {
            schema_hash: schema,
            entries: vec![WorldStateSnapshotEntryV1 {
                field_id: "world.parameters".into(),
                kind: WorldStateElementKindV1::Cell,
                key_hash: None,
                value_hash: world_state_value_hash_v1(&parameters).unwrap(),
            }],
        };
        let block = native.block_with_submitted_work(native.next_header());
        let cert = native.certify_with_world_root(block, snapshot.root().unwrap());
        let tip = native.verifier().verify_retained_decision(&cert).unwrap();
        let world = snapshot.authenticate(&tip).unwrap();
        Self {
            schema,
            parameters,
            snapshot,
            tip,
            world,
        }
    }
    fn evidence(&self, head: &DirectoryHead, bytes: &[u8]) -> DirectoryEvidence {
        DirectoryEvidence::new(
            self.tip.height(),
            &self.snapshot,
            self.parameters.clone(),
            head,
            bytes.to_vec(),
        )
        .unwrap()
    }
    fn proof<'a>(&'a self, native: &'a NativeFinalityFixture) -> DirectoryProof<'a> {
        DirectoryProof {
            network: native.network_id(),
            chain: native.chain_id(),
            schema: self.schema,
            minimum_height: 2,
            tip: &self.tip,
            world: &self.world,
            parameters: &self.parameters,
        }
    }
}
fn relays(keys: &[RelayKeys], chain: &Arc<DirectoryChain>) -> (tempfile::TempDir, Vec<ReadRelay>) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let relays = keys
        .iter()
        .enumerate()
        .map(|(i, key)| {
            let path = root.join(format!("relay-{i}.nrt"));
            let relay = key.open(&path, limits(4, 64, 300_000)).unwrap();
            assert!(relay.install(chain.clone()).unwrap());
            relay
        })
        .collect();
    (dir, relays)
}
fn native() -> NativeFinalityFixture {
    NativeFinalityFixture::start_at("soranet-directory", (now() as u64 - 2) * 1000)
}
fn install(mut head: DirectoryHead, bytes: &[u8]) -> Arc<DirectoryChain> {
    let mut native = native();
    let approved = Approved::certify(&mut native, &mut head);
    Arc::new(DirectoryChain::from_finalized(approved.proof(&native), head, bytes, now()).unwrap())
}
fn route(chain: &Arc<DirectoryChain>) -> ReadRoute {
    let manager = plan(chain).unwrap();
    let id = manager.planned_routes()[0].id;
    ReadRoute::new(chain, &manager, id).unwrap()
}
fn plan(chain: &DirectoryChain) -> Result<CircuitManager, CircuitManagerError> {
    let directory = chain.directory();
    let guards = GuardSelector::new(NonZeroUsize::new(1).unwrap()).select(
        directory,
        None,
        now() as u64,
        AnonymityPolicy::StrictPq,
    )?;
    let mut manager = CircuitManager::new(CircuitManagerConfig::default());
    manager.refresh(directory, &guards, now() as u64, AnonymityPolicy::StrictPq)?;
    Ok(manager)
}
#[test]
fn directory_continuity_rejects_forks_and_unapproved_topology() {
    let start = now();
    let mut native = native();
    let (mut head, bytes, _) = publication(start - 80);
    let approved = Approved::certify(&mut native, &mut head);
    let proof = approved.proof(&native);
    let absent = Parameters::default();
    for invalid in [
        DirectoryProof {
            schema: iroha_crypto::Hash::new(b"foreign schema"),
            ..proof
        },
        DirectoryProof {
            chain: "foreign chain",
            ..proof
        },
        DirectoryProof {
            parameters: &absent,
            ..proof
        },
        DirectoryProof {
            minimum_height: proof.tip.height() + 1,
            ..proof
        },
    ] {
        assert!(matches!(
            DirectoryChain::from_finalized(invalid, head.clone(), &bytes, now()),
            Err(DirectoryError::Commitment)
        ));
    }
    let mut changed = head.clone();
    changed.policy.relays[0].asn += 100;
    assert!(matches!(
        DirectoryChain::from_finalized(proof, changed, &bytes, now()),
        Err(DirectoryError::Commitment)
    ));
    let mut chain = DirectoryChain::from_finalized(proof, head.clone(), &bytes, now()).unwrap();
    assert_eq!(chain.height(), proof.tip.height());
    let manager = plan(&chain).unwrap();
    let original = chain.commitment();
    assert!(chain.advance(proof, head, &bytes, now()).is_err());
    // The blocks keep the time of `native()`, and a block certifies no snapshot of its future.
    let (mut next, bytes, _) = publication(start - 10);
    next.epoch = 2;
    next.previous = [42; 32];
    let fork = Approved::certify(&mut native, &mut next);
    assert!(
        chain
            .advance(fork.proof(&native), next.clone(), &bytes, now())
            .is_err()
    );
    assert_eq!(chain.commitment(), original);
    next.previous = original;
    let approved = Approved::certify(&mut native, &mut next);
    let proof = approved.proof(&native);
    let mixed = DirectoryProof {
        world: &fork.world,
        ..proof
    };
    assert!(chain.advance(mixed, next.clone(), &bytes, now()).is_err());
    let encoded = norito::encode_canonical(&next).unwrap();
    let decoded = DirectoryHead::decode(&encoded).unwrap();
    assert!(DirectoryHead::decode(&encoded[..encoded.len() - 1]).is_err());
    assert!(DirectoryHead::decode(&vec![0; 256 * 1024 + 1]).is_err());
    chain.advance(proof, decoded, &bytes, now()).unwrap();
    assert_eq!(chain.commitment(), next.commitment().unwrap());
    assert!(!circuit_is_authorised_by_directory(
        &manager.circuits[0],
        chain.directory(),
        now() as u64
    ));
}
#[test]
fn missing_bond_or_shared_infrastructure_denies_the_only_path() {
    let start = now() - 1200;
    let (head, bytes, _) = publication(start);
    assert!(plan(&install(head.clone(), &bytes)).is_ok());
    for violation in 0..6 {
        let mut candidate = head.clone();
        let rows = &mut candidate.policy.relays;
        match violation {
            0 => rows[0].operator = rows[1].operator,
            1 => rows[0].hosting = rows[1].hosting,
            2 => rows[0].asn = rows[1].asn,
            3 => rows.iter_mut().for_each(|row| row.bond = None),
            value => rows
                .iter_mut()
                .filter_map(|r| r.bond.as_mut())
                .for_each(|b| {
                    b.bonded_since_unix = if value == 4 {
                        u64::MAX
                    } else {
                        start as u64 + 1
                    }
                }),
        }
        assert!(plan(&install(candidate, &bytes)).is_err());
    }
    let mut unknown = head;
    unknown.policy.relays[0].asn = 0;
    assert!(unknown.commitment().is_err());
}

#[test]
fn shared_signed_keys_or_addresses_override_distinct_operator_labels() {
    for violation in 0..9 {
        let mut entry = None::<RelayCertificateV2>;
        let (head, bytes, _) = publication_with_endpoints(now() - 60, |index, cert| {
            if index == 1 {
                if matches!(violation, 5 | 8) {
                    cert.endpoints[0].quic_multiaddr = "/ip4/8.8.8.8/udp/443/quic".into();
                }
                entry = Some(cert.clone());
            } else if index == 3 {
                let first = entry.as_ref().unwrap();
                match violation {
                    0 => cert.identity_mldsa65.clone_from(&first.identity_mldsa65),
                    1 => cert.endpoints[0].tls_spki_sha256 = first.endpoints[0].tls_spki_sha256,
                    2 => {
                        cert.endpoints[0].quic_multiaddr =
                            "/dns4/relay1.example/udp/443/quic".into()
                    }
                    3 => {
                        cert.endpoints[0].quic_multiaddr =
                            "/dns6/relay1.example/udp/443/quic".into()
                    }
                    5 => {
                        cert.endpoints[0].quic_multiaddr = "/ip6/::ffff:8.8.8.8/udp/443/quic".into()
                    }
                    6 => {
                        cert.endpoints[0].quic_multiaddr =
                            "/dns/relay1.example/udp/8443/quic".into()
                    }
                    8 => cert.endpoints[0].quic_multiaddr = "/ip4/8.8.8.200/udp/443/quic".into(),
                    7 => cert.endpoints[0]
                        .tls_server_name
                        .clone_from(&first.endpoints[0].tls_server_name),
                    _ => cert.endpoints[0]
                        .quic_multiaddr
                        .clone_from(&first.endpoints[0].quic_multiaddr),
                }
            }
        });
        assert!(plan(&install(head, &bytes)).is_err());
    }
}

#[tokio::test(start_paused = true)]
async fn private_read_crosses_three_authenticated_hops() {
    let _stopped = stop_clock();
    let (head, bytes, keys) = publication(now() - 60);
    let chain = install(head, &bytes);
    let (_root, nodes) = relays(&keys, &chain);
    let manager = plan(&chain).unwrap();
    let route = &manager.planned_routes()[0];
    let path = ReadRoute::new(&chain, &manager, route.id).unwrap();
    let payload = vec![0x6b; 135_000];
    let plan = sorafs_car::CarBuildPlan::single_file(&payload).unwrap();
    let manifest = crate::generated_gateway_tests::payload_manifest(&payload, &plan);
    let id = *manifest.digest().unwrap().as_bytes();
    let encoded = manifest.encode().unwrap();
    let source = PublicReadSource::new(id, encoded.clone(), &plan, payload.clone()).unwrap();
    let chunks = &plan.chunks[..1];
    let no_read = |_| async { panic!("transit relay received content request") };
    for (item, request, expected) in [
        (
            ReadItem::Manifest(id),
            ReadRequest::Manifest(id),
            encoded.as_slice(),
        ),
        (
            ReadItem::Chunks {
                manifest: id,
                chunks,
            },
            ReadRequest::Range {
                manifest: id,
                first_byte: 0,
                length: chunks[0].length,
            },
            &payload[..chunks[0].length as usize],
        ),
    ] {
        let (client, entry) = tokio::io::duplex(4096);
        let (ab, middle) = tokio::io::duplex(4096);
        let (bc, exit) = tokio::io::duplex(4096);
        let read = async {
            let circuit = path
                .establish(|d| {
                    assert_eq!(d.relay_id, route.entry.relay_id);
                    async { Ok(client) }
                })
                .await
                .unwrap();
            circuit.read(item).await.unwrap()
        };
        let a = nodes[0].serve(
            entry,
            |d| {
                assert_eq!(d.relay_id, route.middle.relay_id);
                async { Ok(ab) }
            },
            no_read,
        );
        let b = nodes[1].serve(
            middle,
            |d| {
                assert_eq!(d.relay_id, route.exit.relay_id);
                async { Ok(bc) }
            },
            no_read,
        );
        let c = nodes[2].serve(
            exit,
            |_| async { Err::<tokio::io::DuplexStream, _>(io::Error::other("no onward route")) },
            |q| {
                assert_eq!(q, request);
                std::future::ready(source.read(q))
            },
        );
        let (received, a, b, c) = tokio::join!(read, a, b, c);
        a.unwrap();
        b.unwrap();
        c.unwrap();
        assert_eq!(received, expected);
    }
}

#[tokio::test]
async fn verified_fetch_uses_three_distinct_listeners_and_no_direct_fallback() {
    use crate::{OrchestratorConfig, TransportPolicy};
    use tokio::net::{TcpListener, TcpStream};
    let (head, bytes, keys) = publication(now() - 60);
    let chain = install(head, &bytes);
    let (_root, nodes) = relays(&keys, &chain);
    let manager = plan(&chain).unwrap();
    let route = &manager.planned_routes()[0];
    let path = || ReadRoute::new(&chain, &manager, route.id);
    let payload = b"public content fetched through three authenticated relays";
    let car = sorafs_car::CarBuildPlan::single_file(payload).unwrap();
    let manifest = crate::generated_gateway_tests::payload_manifest(payload, &car);
    let id = *manifest.digest().unwrap().as_bytes();
    let source =
        PublicReadSource::new(id, manifest.encode().unwrap(), &car, payload.to_vec()).unwrap();
    let config =
        OrchestratorConfig::default().with_transport_policy(TransportPolicy::SoranetStrict);
    let direct = OrchestratorConfig::default().with_transport_policy(TransportPolicy::DirectOnly);
    let forbidden =
        |_: RelayTarget| -> std::future::Ready<io::Result<TcpStream>> { panic!("unexpected dial") };
    assert!(
        fetch_private(path, &direct, &car, id, forbidden)
            .await
            .is_err()
    );
    let mut excluded = config.clone();
    excluded
        .compliance
        .set_blinded_cid_opt_outs(BTreeSet::from([id]));
    assert!(
        fetch_private(path, &excluded, &car, id, forbidden)
            .await
            .is_err()
    );
    let mut expired = config.clone();
    expired.fetch.session_timeout = Duration::from_nanos(1);
    let err = fetch_private(path, &expired, &car, id, forbidden)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    let mut tiny = config.clone();
    tiny.fetch.max_buffered_bytes = 1;
    assert!(
        fetch_private(path, &tiny, &car, id, forbidden)
            .await
            .is_err()
    );
    // The object fits exactly, but its positive 16 KiB padding bucket does not.
    let unaligned = vec![0x65; 16 * 1024 + 1];
    let unaligned_plan = sorafs_car::CarBuildPlan::single_file(&unaligned).unwrap();
    let pin = crate::generated_gateway_tests::payload_manifest(&unaligned, &unaligned_plan);
    tiny.fetch.max_buffered_bytes = unaligned.len();
    assert!(
        fetch_private(
            path,
            &tiny,
            &unaligned_plan,
            *pin.digest().unwrap().as_bytes(),
            forbidden,
        )
        .await
        .is_err()
    );
    let mut invalid = car.clone();
    invalid.content_length += 1;
    assert!(
        fetch_private(path, &config, &invalid, id, forbidden)
            .await
            .is_err()
    );
    let a = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let b = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let c = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let exchange = fetch_private(path, &config, &car, id, |descriptor| {
        assert_eq!(descriptor.relay_id, route.entry.relay_id);
        TcpStream::connect(a.local_addr().unwrap())
    });
    let relays = async {
        for _ in 0..2 {
            let transit = |_| async { panic!("content reached a transit hop") };
            let first = async {
                let (stream, _) = a.accept().await.unwrap();
                nodes[0]
                    .serve(
                        stream,
                        |d| {
                            assert_eq!(d.relay_id, route.middle.relay_id);
                            TcpStream::connect(b.local_addr().unwrap())
                        },
                        transit,
                    )
                    .await
                    .unwrap();
            };
            let second = async {
                let (stream, _) = b.accept().await.unwrap();
                nodes[1]
                    .serve(
                        stream,
                        |d| {
                            assert_eq!(d.relay_id, route.exit.relay_id);
                            TcpStream::connect(c.local_addr().unwrap())
                        },
                        transit,
                    )
                    .await
                    .unwrap();
            };
            let last = async {
                let (stream, _) = c.accept().await.unwrap();
                nodes[2]
                    .serve(stream, forbidden, |q| std::future::ready(source.read(q)))
                    .await
                    .unwrap();
            };
            tokio::join!(first, second, last);
        }
    };
    let (bytes, ()) = tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(exchange, relays)
    })
    .await
    .unwrap();
    assert_eq!(bytes.unwrap(), payload);
}

// Three relays connected in process. Each serves any number of streams.
struct Swarm {
    nodes: Vec<Arc<ReadRelay>>,
    source: Arc<PublicReadSource>,
    _root: tempfile::TempDir,
}
impl Swarm {
    fn new(keys: &[RelayKeys], chain: &Arc<DirectoryChain>, source: PublicReadSource) -> Self {
        let (root, nodes) = relays(keys, chain);
        Self {
            nodes: nodes.into_iter().map(Arc::new).collect(),
            source: Arc::new(source),
            _root: root,
        }
    }
    fn install(&self, chain: &Arc<DirectoryChain>) {
        for node in &self.nodes {
            assert!(node.install(chain.clone()).unwrap());
        }
    }
    fn dial(&self, relay: &RelayId) -> tokio::io::DuplexStream {
        let (near, far) = tokio::io::duplex(64 * 1024);
        let index = self.nodes.iter().position(|n| n.id() == relay).unwrap();
        let next = Swarm {
            nodes: self.nodes.clone(),
            source: self.source.clone(),
            _root: tempfile::tempdir().unwrap(),
        };
        tokio::spawn(async move {
            let source = next.source.clone();
            let node = next.nodes[index].clone();
            let _ = Box::pin(node.serve(
                far,
                |target| std::future::ready(Ok(next.dial(&target.relay_id))),
                |request| std::future::ready(source.read(request)),
            ))
            .await;
        });
        near
    }
}
fn object(payload: &[u8]) -> (sorafs_car::CarBuildPlan, [u8; 32], PublicReadSource) {
    let car = sorafs_car::CarBuildPlan::single_file(payload).unwrap();
    let manifest = crate::generated_gateway_tests::payload_manifest(payload, &car);
    let id = *manifest.digest().unwrap().as_bytes();
    let encoded = manifest.encode().unwrap();
    let source = PublicReadSource::new(id, encoded, &car, payload.to_vec()).unwrap();
    (car, id, source)
}
fn strict() -> crate::OrchestratorConfig {
    crate::OrchestratorConfig::default()
        .with_transport_policy(crate::TransportPolicy::SoranetStrict)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fetch_follows_a_rotation_and_repeats_only_a_circuit_it_broke() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut native = native();
    let (mut head, bytes, keys) = publication(now() - 120);
    let approved = Approved::certify(&mut native, &mut head);
    let first = Arc::new(
        DirectoryChain::from_finalized(approved.proof(&native), head.clone(), &bytes, now())
            .unwrap(),
    );
    let (second, _, _) = admission::advance_directory(&first, &mut native, head, &bytes, |_, _| {});
    let payload = vec![0x5a; 5 * 1024 * 1024];
    let (car, id, source) = object(&payload);
    let swarm = Swarm::new(&keys, &first, source);

    // The manifest circuit ends, then the payload circuit meets a rotated relay
    // that no longer accepts the old directory. Only that circuit is repeated.
    let current = std::sync::Mutex::new(first.clone());
    let dials = AtomicUsize::new(0);
    let received = fetch_private(
        || Ok(route(&current.lock().unwrap())),
        &strict(),
        &car,
        id,
        |target| {
            if dials.fetch_add(1, Ordering::Relaxed) == 1 {
                for node in &swarm.nodes {
                    node.suspend();
                }
                swarm.install(&second);
                *current.lock().unwrap() = second.clone();
            }
            std::future::ready(Ok(swarm.dial(&target.relay_id)))
        },
    )
    .await
    .unwrap();
    assert_eq!(received, payload);
    assert_eq!(dials.load(Ordering::Relaxed), 4);

    // Without a newer directory the same failure ends the fetch at once.
    for node in &swarm.nodes {
        node.suspend();
    }
    let failed = AtomicUsize::new(0);
    let stopped = fetch_private(
        || Ok(route(&second)),
        &strict(),
        &car,
        id,
        |target| {
            failed.fetch_add(1, Ordering::Relaxed);
            std::future::ready(Ok(swarm.dial(&target.relay_id)))
        },
    )
    .await;
    assert!(stopped.is_err());
    assert_eq!(failed.load(Ordering::Relaxed), 1);
}

/// Measure the largest object at the most expensive approved puzzle. Run with
/// `cargo test --release -p sorafs_orchestrator --lib -- --ignored --nocapture
/// largest_private_read_at_production_cost`.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "solves about one hundred production puzzles"]
async fn largest_private_read_at_production_cost() {
    let (mut head, bytes, keys) = publication(now() - 60);
    head.policy.read_puzzle = ReadPuzzle {
        memory_kib: 64 * 1024,
        time_cost: 2,
        lanes: 1,
        difficulty: 6,
        min_ttl_secs: 30,
        max_future_skew_secs: 300,
    };
    let chain = install(head, &bytes);
    let mut payload = vec![0; sorafs_car::multi_fetch::MAX_EAGER_PAYLOAD_BYTES as usize];
    for (index, byte) in payload.iter_mut().enumerate() {
        *byte = (index / 4096) as u8;
    }
    let (car, id, source) = object(&payload);
    let swarm = Swarm::new(&keys, &chain, source);
    let config = strict();
    let start = std::time::Instant::now();
    let mut dials = 0;
    let received = fetch_private(
        || Ok(route(&chain)),
        &config,
        &car,
        id,
        |target| {
            dials += 1;
            std::future::ready(Ok(swarm.dial(&target.relay_id)))
        },
    )
    .await
    .unwrap();
    println!(
        "{} bytes, {dials} circuits, {:?} of a {:?} session",
        received.len(),
        start.elapsed(),
        config.fetch.session_timeout
    );
    assert!(received == payload);
}

#[tokio::test]
async fn substituted_relay_and_withdrawn_guard_never_forward() {
    let (head, bytes, keys) = publication(now() - 60);
    let chain = install(head, &bytes);
    let (_root, nodes) = relays(&keys, &chain);
    let mut manager = plan(&chain).unwrap();
    let id = manager.planned_routes()[0].id;
    let path = ReadRoute::new(&chain, &manager, id).unwrap();
    let (client, relay) = tokio::io::duplex(4096);
    let open = path.establish(|_| async { Ok(client) });
    let forbidden = |_: RelayTarget| -> std::future::Ready<io::Result<tokio::io::DuplexStream>> {
        panic!("unexpected dial")
    };
    let wrong_hop = nodes[1].serve(relay, forbidden, |_| async { panic!("invalid path read") });
    let (result, served) = tokio::join!(open, wrong_hop);
    assert!(result.is_err());
    assert!(served.is_err());
    drop(result);
    assert!(
        manager
            .refresh(
                chain.directory(),
                &GuardSet::new(vec![]),
                now() as u64,
                AnonymityPolicy::StrictPq
            )
            .is_err()
    );
    assert!(manager.planned_routes().is_empty());
    assert!(ReadRoute::new(&chain, &manager, id).is_err());
}

#[test]
fn durable_directory_resumes_refreshes_and_rejects_certified_rollback() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().join("profile");
    let start = now();
    let mut native = native();
    let (mut first, bytes, _) = publication(start - 80);
    let approved = Approved::certify(&mut native, &mut first);
    let proof = approved.proof(&native);
    assert!(DirectoryStore::resume(&root, proof, first.clone(), &bytes, now()).is_err());
    let store = DirectoryStore::create(&root, proof, first.clone(), &bytes, now()).unwrap();
    assert!(DirectoryStore::resume(&root, proof, first.clone(), &bytes, now()).is_err());
    assert_eq!(store.chain().height(), proof.tip.height());
    drop(store);
    assert!(DirectoryStore::create(&root, proof, first.clone(), &bytes, now()).is_err());
    let store = DirectoryStore::resume(&root, proof, first.clone(), &bytes, now()).unwrap();
    let refreshed = Approved::certify(&mut native, &mut first);
    let store = store
        .update(refreshed.proof(&native), first.clone(), &bytes, now())
        .unwrap();
    assert_eq!(store.chain().height(), refreshed.tip.height());
    drop(store);
    assert!(
        DirectoryStore::resume(&root, approved.proof(&native), first.clone(), &bytes, now())
            .is_err()
    );

    let mut fork = first.clone();
    fork.policy.relays[0].asn += 100;
    let conflict = Approved::certify(&mut native, &mut fork);
    assert!(DirectoryStore::resume(&root, conflict.proof(&native), fork, &bytes, now()).is_err());

    // The blocks keep the time of `native()`, and a block certifies no snapshot of its future.
    let (mut next, second, _) = publication(start - 10);
    next.epoch = 2;
    next.previous = first.commitment().unwrap();
    let successor = Approved::certify(&mut native, &mut next);
    // A successor can be verified even after the previous snapshot expired.
    let at = start + 3550;
    let store =
        DirectoryStore::resume(&root, successor.proof(&native), next.clone(), &second, at).unwrap();
    assert_eq!(store.chain().commitment(), next.commitment().unwrap());
    drop(store);
    let rollback = Approved::certify(&mut native, &mut first);
    assert!(DirectoryStore::resume(&root, rollback.proof(&native), first, &bytes, now()).is_err());
    assert!(DirectoryStore::resume(&root, successor.proof(&native), next, &second, at).is_ok());
}

#[test]
fn durable_directory_never_repairs_deleted_or_changed_state_implicitly() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().join("profile");
    let mut native = native();
    let (mut head, bytes, _) = publication(now() - 60);
    let approved = Approved::certify(&mut native, &mut head);
    let proof = approved.proof(&native);
    let store = DirectoryStore::create(&root, proof, head.clone(), &bytes, now()).unwrap();
    let state = root.join("directory.nrt");
    let mut damaged = std::fs::read(&state).unwrap();
    damaged[8] ^= 1;
    std::fs::write(&state, &damaged).unwrap();
    assert!(store.update(proof, head.clone(), &bytes, now()).is_err());
    assert!(DirectoryStore::resume(&root, proof, head.clone(), &bytes, now()).is_err());
    assert_eq!(std::fs::read(&state).unwrap(), damaged);
    std::fs::remove_file(&state).unwrap();
    assert!(DirectoryStore::resume(&root, proof, head.clone(), &bytes, now()).is_err());
    assert!(DirectoryStore::create(&root, proof, head, &bytes, now()).is_err());
    assert!(!state.exists());
}

#[test]
fn public_source_requires_an_exact_manifest_and_verified_member_chunks() {
    let payload = b"public fixture".to_vec();
    let plan = sorafs_car::CarBuildPlan::single_file(&payload).unwrap();
    let manifest = crate::generated_gateway_tests::payload_manifest(&payload, &plan);
    let encoded = manifest.encode().unwrap();
    let id = *manifest.digest().unwrap().as_bytes();
    let foreign = [75; 32];
    let load = |pin, plan: &sorafs_car::CarBuildPlan, bytes| {
        PublicReadSource::new(pin, encoded.clone(), plan, bytes)
    };
    assert!(load(foreign, &plan, payload.clone()).is_err());
    let mut changed = payload.clone();
    changed[0] ^= 1;
    assert!(load(id, &plan, changed).is_err());
    let mut changed = plan.clone();
    changed.chunks[0].digest = foreign;
    assert!(load(id, &changed, payload.clone()).is_err());
    let mut oversized = plan.clone();
    oversized.content_length = sorafs_car::multi_fetch::MAX_EAGER_PAYLOAD_BYTES + 1;
    assert!(load(id, &oversized, payload.clone()).is_err());
    let source = load(id, &plan, payload).unwrap();
    assert!(source.read(ReadRequest::Manifest(foreign)).is_err());
    let length = plan.chunks[0].length;
    for (manifest, offset, length) in [(foreign, 0, length), (id, 0, length + 1), (id, 1, length)] {
        let request = ReadRequest::Range {
            manifest,
            first_byte: offset,
            length,
        };
        assert!(source.read(request).is_err());
    }
}

#[test]
fn catch_up_verifies_every_missed_publication_without_exposing_expired_routes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().join("profile");
    let time = now();
    let mut native =
        NativeFinalityFixture::start_at("soranet-directory", (time as u64 - 600) * 1000);
    let (mut first, base, _) = publication(time - 4000);
    let enrolled = Approved::certify(&mut native, &mut first);
    let (mut second, missed, _) = publication(time - 3800);
    second.epoch = 2;
    second.previous = first.commitment().unwrap();
    let historical = Approved::certify(&mut native, &mut second);
    let (mut third, latest, _) = publication(time - 1000);
    third.epoch = 3;
    third.previous = second.commitment().unwrap();
    let current = Approved::certify(&mut native, &mut third);
    drop(DirectoryStore::create(&root, enrolled.proof(&native), first, &base, time - 600).unwrap());
    let saved = std::fs::read(root.join("directory.nrt")).unwrap();
    assert!(
        DirectoryStore::resume(
            &root,
            historical.proof(&native),
            second.clone(),
            &missed,
            time
        )
        .is_err()
    );
    assert!(
        DirectoryStore::resume(&root, current.proof(&native), third.clone(), &latest, time)
            .is_err()
    );
    let link = (historical.proof(&native), second.clone(), missed.as_slice());
    for invalid in [
        vec![(enrolled.proof(&native), second.clone(), missed.as_slice())],
        vec![(historical.proof(&native), second.clone(), base.as_slice())],
        vec![link.clone(), link.clone()],
    ] {
        assert!(
            DirectoryStore::resume_with_history(
                &root,
                invalid,
                current.proof(&native),
                third.clone(),
                &latest,
                time,
            )
            .is_err()
        );
        assert_eq!(std::fs::read(root.join("directory.nrt")).unwrap(), saved);
    }
    let store = DirectoryStore::resume_with_history(
        &root,
        [link],
        current.proof(&native),
        third.clone(),
        &latest,
        time,
    )
    .unwrap();
    assert_eq!(store.chain().height(), current.tip.height());
    assert_eq!(store.chain().commitment(), third.commitment().unwrap());
    assert!(plan(store.chain()).is_ok());
    drop(store);
    assert!(DirectoryStore::resume(&root, current.proof(&native), third, &latest, time).is_ok());
}

#[test]
fn early_certification_cannot_become_active_on_local_time_alone() {
    let time = now();
    let mut native =
        NativeFinalityFixture::start_at("soranet-directory", (time as u64 - 600) * 1000);
    let (mut head, bytes, _) = publication(time - 30);
    let early = Approved::certify(&mut native, &mut head);
    assert!(
        DirectoryChain::from_finalized(early.proof(&native), head.clone(), &bytes, time).is_err()
    );

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().join("profile");
    let (mut first, base, _) = publication(time - 800);
    let valid = Approved::certify(&mut native, &mut first);
    drop(DirectoryStore::create(&root, valid.proof(&native), first.clone(), &base, time).unwrap());
    head.epoch = 2;
    head.previous = first.commitment().unwrap();
    let premature = Approved::certify(&mut native, &mut head);
    assert!(DirectoryStore::resume(&root, premature.proof(&native), head, &bytes, time).is_err());
    assert!(DirectoryStore::resume(&root, valid.proof(&native), first, &base, time).is_ok());
}

#[test]
fn an_archive_records_only_contiguous_verified_publications() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let time = now();
    let mut native =
        NativeFinalityFixture::start_at("soranet-directory", (time as u64 - 600) * 1000);
    let archive =
        DirectoryArchive::open(root.join("archive"), native.network_id(), native.chain_id())
            .unwrap();
    assert!(archive.checkpoint().unwrap().is_none());
    assert!(archive.version().unwrap().is_none());
    assert!(archive.open_store(root.join("profile"), time).is_err());
    assert!(!root.join("profile").exists());

    let (mut head, mut bytes, _) = publication(time - 4000);
    let mut previous = [0; 32];
    let mut publications = Vec::new();
    for (epoch, start) in [(1, time - 3000), (2, time - 2000), (3, time - 1000)] {
        let (next, snapshot, _) = publication(start);
        bytes = snapshot;
        head = DirectoryHead {
            epoch,
            previous,
            ..next
        };
        // A governed catalog change gives a later World another reviewed schema.
        let schema = native_world_schema_family_v1()[usize::try_from(epoch).unwrap() - 1];
        let approved = Approved::certify_under(&mut native, &mut head, schema);
        previous = head.commitment().unwrap();
        publications.push((native.checkpoint(), approved.evidence(&head, &bytes)));
    }
    let record = |(checkpoint, evidence): &(_, DirectoryEvidence)| {
        archive.record(checkpoint, evidence.clone(), time)
    };

    // A publisher learns at once that its World cut does not hold the head.
    let (mut other, snapshot, _) = publication(time - 900);
    let cut = Approved::certify(&mut native, &mut other);
    for (world, parameters, approved) in [
        (&cut.snapshot, cut.parameters.clone(), &head),
        (&cut.snapshot, Parameters::default(), &other),
        (
            &WorldStateSnapshotV1 {
                entries: Vec::new(),
                ..cut.snapshot.clone()
            },
            cut.parameters.clone(),
            &other,
        ),
    ] {
        let height = cut.tip.height();
        let refused = DirectoryEvidence::new(height, world, parameters, approved, snapshot.clone());
        assert!(matches!(refused, Err(DirectoryError::Commitment)));
    }

    // A mirror cannot pair evidence with another block, snapshot or network.
    let (first, second) = (&publications[0], &publications[1]);
    let encoded = first.1.encode().unwrap();
    assert_eq!(DirectoryEvidence::decode(&encoded).unwrap(), first.1);
    assert!(DirectoryEvidence::decode(&encoded[..encoded.len() - 1]).is_err());
    assert!(archive.record(&second.0, first.1.clone(), time).is_err());
    let foreign = DirectoryArchive::open(root.join("foreign"), native.network_id(), "other");
    assert!(
        foreign
            .unwrap()
            .record(&first.0, first.1.clone(), time)
            .is_err()
    );
    let (mut swapped, _, _) = publication(time - 3000);
    let approved = Approved::certify(&mut native, &mut swapped);
    let wrong = approved.evidence(&swapped, &publication(time - 2999).1);
    assert!(archive.record(&native.checkpoint(), wrong, time).is_err());
    let (mut unknown, snapshot, _) = publication(time - 3000);
    let schema = iroha_crypto::Hash::new(b"foreign schema");
    let approved = Approved::certify_under(&mut native, &mut unknown, schema);
    let evidence = approved.evidence(&unknown, &snapshot);
    assert!(
        archive
            .record(&native.checkpoint(), evidence, time)
            .is_err()
    );
    assert!(archive.version().unwrap().is_none());

    assert_eq!(record(first).unwrap(), 1);
    let store = archive.open_store(root.join("profile"), time).unwrap();
    assert_eq!(store.chain().epoch(), 1);
    let version = archive.version().unwrap();
    assert_eq!(archive.version().unwrap(), version);
    assert!(
        record(&publications[2]).is_err(),
        "a publication was skipped"
    );
    assert_eq!(archive.version().unwrap(), version);
    assert_eq!(record(second).unwrap(), 2);
    assert_ne!(archive.version().unwrap(), version);
    assert_eq!(record(&publications[2]).unwrap(), 3);
    assert!(record(first).is_err() && record(second).is_err());
    assert_eq!(
        archive.checkpoint().unwrap().unwrap().height(),
        publications[2].0.height()
    );

    // An open store and a restarted one both follow every missed publication.
    let store = archive.refresh_store(store, time).unwrap();
    assert_eq!(store.chain().commitment(), previous);
    drop(store);
    let store = archive.open_store(root.join("profile"), time).unwrap();
    assert_eq!(store.chain().epoch(), 3);

    // A later proof of the same publication replaces the entry.
    let refreshed = Approved::certify(&mut native, &mut head);
    let version = archive.version().unwrap();
    let evidence = refreshed.evidence(&head, &bytes);
    assert_eq!(
        archive
            .record(&native.checkpoint(), evidence, time)
            .unwrap(),
        3
    );
    assert_ne!(archive.version().unwrap(), version);
    assert!(record(&publications[2]).is_err(), "an older proof");
    let store = archive.refresh_store(store, time).unwrap();
    assert_eq!(store.chain().height(), refreshed.tip.height());
}
