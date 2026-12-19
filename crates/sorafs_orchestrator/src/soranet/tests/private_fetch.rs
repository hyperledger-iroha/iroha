//! Authenticated directory continuity and three independent relay endpoints.
mod admission;
mod quic;
use super::*;
use crate::soranet::circuit::{Hop, PublicReadSource, ReadRequest, RelayTarget};
use crate::soranet::circuit::{ReadPuzzle, ReadRelay};
use iroha_crypto::soranet::replay::ReplayLedgerLimits;
use iroha_crypto::{Algorithm, KeyPair, sha256, soranet::handshake::RelayAuthenticationSignerV1};
use iroha_data_model::{
    parameter::{Parameter, Parameters},
    sumeragi_finality::{
        VerifiedSumeragiBlock, VerifiedWorldStateSnapshotV1, WorldStateElementKindV1,
        WorldStateSnapshotEntryV1, WorldStateSnapshotV1, test_fixtures::NativeFinalityFixture,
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
fn publication(start: i64) -> (DirectoryHead, Vec<u8>, Vec<RelayAuthenticationSignerV1>) {
    publication_with_endpoints(start, |_, _| {})
}
fn publication_with_endpoints(
    start: i64,
    mut configure: impl FnMut(u8, &mut RelayCertificateV2),
) -> (DirectoryHead, Vec<u8>, Vec<RelayAuthenticationSignerV1>) {
    let issuer = SigningKey::from_bytes(&[11; 32]);
    let ed = issuer.verifying_key().to_bytes();
    let pq = generate_mldsa_keypair(MlDsaSuite::MlDsa65).unwrap();
    let fingerprint = compute_issuer_fingerprint(&ed, pq.public_key()).unwrap();
    let (mut snapshot, template) = build_directory_snapshot([1; 32]);
    snapshot.published_at_unix = start;
    snapshot.valid_after_unix = start;
    snapshot.valid_until_unix = start + 3600;
    snapshot.issuers = vec![GuardDirectoryIssuerV1 {
        fingerprint,
        ed25519_public: ed,
        mldsa65_public: pq.public_key().to_vec(),
    }];
    snapshot.relays.clear();
    let mut signers = Vec::new();
    let mut relays = Vec::new();
    let asset = asset_definition("xor");
    for i in 1..=3u8 {
        let identity = Arc::new(KeyPair::from_seed(vec![i; 32], Algorithm::Ed25519));
        let ml = Arc::new(KeyPair::from_seed(vec![i + 4; 32], Algorithm::MlDsa));
        let relay = identity
            .public_key()
            .try_to_bytes()
            .unwrap()
            .1
            .try_into()
            .unwrap();
        let mut cert = template.certificate.clone();
        cert.relay_id = relay;
        cert.identity_ed25519 = relay;
        cert.identity_mldsa65 = ml.public_key().try_to_bytes().unwrap().1.to_vec();
        cert.descriptor_commit = [i; 32];
        cert.issuer_fingerprint = fingerprint;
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
        let certificate = cert
            .issue(&issuer, pq.secret_key())
            .unwrap()
            .try_to_cbor()
            .unwrap();
        signers.push(
            RelayAuthenticationSignerV1::try_new(identity, ml, sha256(&certificate)).unwrap(),
        );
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
    (head, bytes, signers)
}
struct Approved {
    parameters: Parameters,
    tip: VerifiedSumeragiBlock,
    world: VerifiedWorldStateSnapshotV1,
}
impl Approved {
    fn certify(native: &mut NativeFinalityFixture, head: &mut DirectoryHead) -> Self {
        head.network = *native.network_id().as_bytes();
        let mut parameters = Parameters::default();
        parameters.set_parameter(Parameter::Custom(head.parameter().unwrap()));
        let snapshot = WorldStateSnapshotV1 {
            schema_hash: iroha_crypto::Hash::new(b"synthetic directory schema"),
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
            parameters,
            tip,
            world,
        }
    }
    fn proof<'a>(&'a self, native: &'a NativeFinalityFixture) -> DirectoryProof<'a> {
        DirectoryProof {
            network: native.network_id(),
            chain: native.chain_id(),
            schema: iroha_crypto::Hash::new(b"synthetic directory schema"),
            minimum_height: 2,
            tip: &self.tip,
            world: &self.world,
            parameters: &self.parameters,
        }
    }
}
fn relays(keys: &[RelayAuthenticationSignerV1]) -> (tempfile::TempDir, Vec<ReadRelay<'_>>) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let relays = keys
        .iter()
        .enumerate()
        .map(|(i, key)| {
            ReadRelay::create(
                key,
                &root.join(format!("relay-{i}.nrt")),
                ReplayLedgerLimits::new(64, 300_000).unwrap(),
                NonZeroUsize::new(4).unwrap(),
            )
            .unwrap()
        })
        .collect();
    (dir, relays)
}
fn native() -> NativeFinalityFixture {
    NativeFinalityFixture::start_at("soranet-directory", (now() as u64 - 2) * 1000)
}
fn install(mut head: DirectoryHead, bytes: &[u8]) -> DirectoryChain {
    let mut native = native();
    let approved = Approved::certify(&mut native, &mut head);
    DirectoryChain::from_finalized(approved.proof(&native), head, bytes, now()).unwrap()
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
    let mut native = native();
    let (mut head, bytes, _) = publication(now() - 80);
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
    let (mut next, bytes, _) = publication(now() - 10);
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
    for violation in 0..6 {
        let mut entry = None::<RelayCertificateV2>;
        let (head, bytes, _) = publication_with_endpoints(now() - 60, |index, cert| {
            if index == 1 {
                if violation == 5 {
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
                    _ => cert.endpoints[0]
                        .quic_multiaddr
                        .clone_from(&first.endpoints[0].quic_multiaddr),
                }
            }
        });
        assert!(plan(&install(head, &bytes)).is_err());
    }
}

#[tokio::test]
async fn private_read_crosses_three_authenticated_hops() {
    let (head, bytes, keys) = publication(now() - 60);
    let (_root, nodes) = relays(&keys);
    let chain = install(head, &bytes);
    let manager = plan(&chain).unwrap();
    let route = &manager.planned_routes()[0];
    let payload = vec![0x6b; 135_000];
    let plan = sorafs_car::CarBuildPlan::single_file(&payload).unwrap();
    let manifest = crate::generated_gateway_tests::payload_manifest(&payload, &plan);
    let id = *manifest.digest().unwrap().as_bytes();
    let encoded = manifest.encode().unwrap();
    let source = PublicReadSource::new(id, encoded.clone(), &plan, payload.clone()).unwrap();
    let chunk = &plan.chunks[0];
    let no_read = |_| async { panic!("transit relay received content request") };
    for (request, expected) in [
        (ReadRequest::Manifest(id), encoded.as_slice()),
        (
            ReadRequest::Chunk {
                manifest: id,
                digest: chunk.digest,
            },
            &payload[..chunk.length as usize],
        ),
    ] {
        let (client, entry) = tokio::io::duplex(4096);
        let (ab, middle) = tokio::io::duplex(4096);
        let (bc, exit) = tokio::io::duplex(4096);
        let read = async {
            let circuit = chain
                .establish(&manager, route.id, |d| {
                    assert_eq!(d.relay_id, route.entry.relay_id);
                    async { Ok(client) }
                })
                .await
                .unwrap();
            circuit.read(request).await.unwrap()
        };
        let a = chain.serve_hop(
            Hop::Entry,
            &nodes[0],
            entry,
            |d| {
                assert_eq!(d.relay_id, route.middle.relay_id);
                async { Ok(ab) }
            },
            no_read,
        );
        let b = chain.serve_hop(
            Hop::Middle,
            &nodes[1],
            middle,
            |d| {
                assert_eq!(d.relay_id, route.exit.relay_id);
                async { Ok(bc) }
            },
            no_read,
        );
        let c = chain.serve_hop(
            Hop::Exit,
            &nodes[2],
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
    let (_root, nodes) = relays(&keys);
    let chain = install(head, &bytes);
    let manager = plan(&chain).unwrap();
    let route = &manager.planned_routes()[0];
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
        chain
            .fetch_private(&manager, route.id, &direct, &car, id, forbidden)
            .await
            .is_err()
    );
    let mut excluded = config.clone();
    excluded
        .compliance
        .set_blinded_cid_opt_outs(BTreeSet::from([id]));
    assert!(
        chain
            .fetch_private(&manager, route.id, &excluded, &car, id, forbidden)
            .await
            .is_err()
    );
    let mut expired = config.clone();
    expired.fetch.session_timeout = Duration::from_nanos(1);
    let err = chain
        .fetch_private(&manager, route.id, &expired, &car, id, forbidden)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    let mut tiny = config.clone();
    tiny.fetch.max_buffered_bytes = 1;
    assert!(
        chain
            .fetch_private(&manager, route.id, &tiny, &car, id, forbidden)
            .await
            .is_err()
    );
    // The object fits exactly, but its positive 16 KiB padding bucket does not.
    let unaligned = vec![0x65; 16 * 1024 + 1];
    let unaligned_plan = sorafs_car::CarBuildPlan::single_file(&unaligned).unwrap();
    let pin = crate::generated_gateway_tests::payload_manifest(&unaligned, &unaligned_plan);
    tiny.fetch.max_buffered_bytes = unaligned.len();
    assert!(
        chain
            .fetch_private(
                &manager,
                route.id,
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
        chain
            .fetch_private(&manager, route.id, &config, &invalid, id, forbidden)
            .await
            .is_err()
    );
    let a = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let b = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let c = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let exchange = chain.fetch_private(&manager, route.id, &config, &car, id, |descriptor| {
        assert_eq!(descriptor.relay_id, route.entry.relay_id);
        TcpStream::connect(a.local_addr().unwrap())
    });
    let relays = async {
        for _ in 0..=car.chunks.len() {
            let transit = |_| async { panic!("content reached a transit hop") };
            let first = async {
                let (stream, _) = a.accept().await.unwrap();
                chain
                    .serve_hop(
                        Hop::Entry,
                        &nodes[0],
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
                chain
                    .serve_hop(
                        Hop::Middle,
                        &nodes[1],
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
                chain
                    .serve_hop(Hop::Exit, &nodes[2], stream, forbidden, |q| {
                        std::future::ready(source.read(q))
                    })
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

#[tokio::test]
async fn substituted_relay_and_withdrawn_guard_never_forward() {
    let (head, bytes, keys) = publication(now() - 60);
    let (_root, nodes) = relays(&keys);
    let chain = install(head, &bytes);
    let mut manager = plan(&chain).unwrap();
    let id = manager.planned_routes()[0].id;
    let (client, relay) = tokio::io::duplex(4096);
    let open = chain.establish(&manager, id, |_| async { Ok(client) });
    let forbidden = |_: RelayTarget| -> std::future::Ready<io::Result<tokio::io::DuplexStream>> {
        panic!("unexpected dial")
    };
    let wrong_hop = chain.serve_hop(Hop::Middle, &nodes[1], relay, forbidden, |_| async {
        panic!("invalid path read")
    });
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
    assert!(chain.establish(&manager, id, forbidden).await.is_err());
}

#[test]
fn durable_directory_resumes_refreshes_and_rejects_certified_rollback() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap().join("profile");
    let mut native = native();
    let (mut first, bytes, _) = publication(now() - 80);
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

    let (mut next, second, _) = publication(now() - 10);
    next.epoch = 2;
    next.previous = first.commitment().unwrap();
    let successor = Approved::certify(&mut native, &mut next);
    // A successor can be verified even after the previous snapshot expired.
    let at = now() + 3550;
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
    let digest = plan.chunks[0].digest;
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
    assert!(
        source
            .read(ReadRequest::Chunk {
                manifest: foreign,
                digest
            })
            .is_err()
    );
    assert!(
        source
            .read(ReadRequest::Chunk {
                manifest: id,
                digest: foreign
            })
            .is_err()
    );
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
