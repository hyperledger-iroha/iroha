//! Private reads from the publisher's commands to the reader's bytes.
//!
//! The shipped `directory` program makes every identity, certificate, snapshot and head at
//! the time of the call. Four relays serve on 127.0.0.1 from their configuration files,
//! through the entry that skips only the closed QUIC gate. A certified fixture stands for
//! the chain, and each party verifies and records its evidence as `private-read update` does.
use futures_util::future::join_all;
use iroha_crypto::soranet::{directory::compute_snapshot_digest, handshake::SORANET_QUIC_ALPN};
use iroha_data_model::{
    asset::AssetDefinitionId,
    block::BlockHeader,
    parameter::{Parameter, Parameters},
    soranet::incentives::{RelayBondLedgerEntryV1, RelayBondPolicyV1},
    sumeragi_finality::{
        SumeragiFinalityCheckpoint, WorldStateElementKindV1, WorldStateSnapshotEntryV1,
        WorldStateSnapshotV1, ironwood_world_schema_v1, test_fixtures::NativeFinalityFixture,
        world_state_value_hash_v1,
    },
};
use iroha_fs::{PrivateDirectory, PublishMode};
use iroha_model_base::domain::DomainId;
use iroha_service_model::soranet::TransportPolicy;
use norito::{json, json::Value};
use quinn::{Connection, ConnectionError, Endpoint, crypto::rustls::QuicClientConfig};
use sorafs_orchestrator::{
    OrchestratorConfig,
    soranet::{
        DirectoryArchive, DirectoryEvidence, DirectoryHead, PrivateReader,
        circuit::{
            PRIVATE_READ_ALPN,
            pinned::PinnedObject,
            quic::{ReadConnector, local, tls_roots},
            single_file_plan,
        },
    },
};
use soranet_relay::{
    config::RelayConfig,
    metrics::PrivateReadMetrics,
    private_read::{PrivateReads, loopback},
};
use std::{
    future::Ready,
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    num::NonZeroUsize,
    path::PathBuf,
    process::{Command, Output},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::{sync::Notify, time::sleep};

const RELAYS: [(&str, &[&str]); 4] = [
    ("alpha", &["entry", "middle"]),
    ("beta", &["entry", "middle"]),
    ("gamma", &["middle", "exit"]),
    ("delta", &["middle", "exit"]),
];
/// Certified addresses in the same order. The test sockets send to 127.0.0.1 instead.
const ADDRESSES: [&str; 4] = ["8.8.8.8", "1.1.1.1", "9.9.9.9", "93.184.216.34"];
/// Limit for a step that other processes on the machine may delay.
const PATIENCE: Duration = Duration::from_secs(120);

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn directory(arguments: &[&str]) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_directory"))
        .args(arguments)
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{arguments:?}: {errors}");
    output
}

/// A committed publication as everyone but the publisher sees it.
struct Publication {
    checkpoint: SumeragiFinalityCheckpoint,
    evidence: Vec<u8>,
    commitment: String,
    /// Names of the publisher's files.
    head: String,
    snapshot: String,
    /// Second of the ceremony. The next one must be later.
    at: u64,
}

struct Relay {
    name: &'static str,
    id: [u8; 32],
    port: u16,
    config: PathBuf,
    metrics: Arc<PrivateReadMetrics>,
    service: Option<PrivateReads>,
}

struct Site {
    chain: NativeFinalityFixture,
    root: PathBuf,
    files: PrivateDirectory,
    relays: Vec<Relay>,
    /// Snapshot of the first ceremony, which certifies every relay.
    first: String,
    object: PinnedObject,
    _tmp: tempfile::TempDir,
}

impl Site {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap().join("site");
        let files = PrivateDirectory::open_or_create(&root).unwrap();
        let mut site = Self {
            chain: NativeFinalityFixture::start_at("private-read-site", (now() - 60) * 1000),
            root,
            files,
            relays: Vec::new(),
            first: String::new(),
            object: PinnedObject::new(&[0x42; 300_000]),
            _tmp: tmp,
        };
        directory(&["issuer-keys", "--keys-out", &site.path("issuer")]);
        let mut roots = String::new();
        for (name, _) in RELAYS {
            let (manifest, public) = (format!("{name}.json"), format!("{name}.public.json"));
            directory(&[
                "relay-identity",
                "--manifest-out",
                &site.path(&manifest),
                "--public-out",
                &site.path(&public),
            ]);
            let tls = rcgen::generate_simple_self_signed([format!("{name}.example")]).unwrap();
            site.write(&format!("{name}.crt"), tls.cert.pem().as_bytes());
            site.write(
                &format!("{name}.key"),
                tls.signing_key.serialize_pem().as_bytes(),
            );
            roots += &tls.cert.pem();
        }
        site.write("roots.pem", roots.as_bytes());
        // Free now, and bound again when the relay starts.
        let ports: Vec<_> = RELAYS
            .iter()
            .map(|_| UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap())
            .collect();
        for ((name, _), socket) in RELAYS.iter().zip(&ports) {
            let port = socket.local_addr().unwrap().port();
            let relay = site.register(name, port);
            site.relays.push(relay);
        }
        // A relay starts only with its certificate and a directory that lists it.
        site.first = site.issue("first", "issuer", &RELAYS.map(|(name, _)| name));
        for relay in &site.relays {
            site.configure(relay);
        }
        site
    }

    fn path(&self, name: &str) -> String {
        self.root.join(name).to_str().unwrap().to_owned()
    }

    fn read(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.root.join(name)).unwrap()
    }

    fn write(&self, name: &str, bytes: &[u8]) {
        self.files
            .write_atomic(name, bytes, PublishMode::Replace)
            .unwrap();
    }

    fn write_json(&self, name: &str, value: &Value) {
        self.write(name, &json::to_vec(value).unwrap());
    }

    fn public_identity(&self, name: &str) -> Value {
        json::from_slice(&self.read(&format!("{name}.public.json"))).unwrap()
    }

    fn register(&self, name: &'static str, port: u16) -> Relay {
        let mut id = [0; 32];
        let public = self.public_identity(name);
        hex::decode_to_slice(public["ed25519_hex"].as_str().unwrap(), &mut id).unwrap();
        Relay {
            name,
            id,
            port,
            config: self.root.join(format!("{name}.config.json")),
            metrics: Arc::default(),
            service: None,
        }
    }

    /// Write the configuration file of one relay host, as its operator does.
    fn configure(&self, relay: &Relay) {
        let (name, port) = (relay.name, relay.port);
        self.object.store(&self.root.join(format!("{name}.pins")));
        let issuer = |key: &str| {
            let path = self
                .root
                .join("issuer")
                .join(format!("issuer_{key}_public.hex"));
            let key = std::fs::read(path).unwrap();
            String::from_utf8(key).unwrap().trim().to_owned()
        };
        let bundle = self
            .root
            .join("first.certificates")
            .join(format!("{name}.src.cbor"));
        let digest = hex::encode(compute_snapshot_digest(&self.read(&self.first)));
        self.write_json(
            &format!("{name}.config.json"),
            &json!({
                "mode": "Middle",
                "listen": "127.0.0.1:0",
                "tls": {
                    "certificate_path": (self.path(&format!("{name}.crt"))),
                    "private_key_path": (self.path(&format!("{name}.key")))
                },
                "handshake": {
                    "descriptor_manifest_path": (self.path(&format!("{name}.json"))),
                    "descriptor_commit_hex":
                        (self.public_identity(name)["descriptor_commit_hex"].clone()),
                    "certificate": {
                        "bundle_path": (bundle.to_str().unwrap()),
                        "issuer_ed25519_hex": (issuer("ed25519")),
                        "issuer_mldsa_hex": (issuer("mldsa"))
                    }
                },
                "guard_directory": {
                    "snapshot_path": (self.path(&self.first)),
                    "expected_snapshot_digest_hex": digest
                },
                "private_read": {
                    "listen": (format!("127.0.0.1:{port}")),
                    "tls_certificate_path": (self.path(&format!("{name}.crt"))),
                    "tls_private_key_path": (self.path(&format!("{name}.key"))),
                    "tls_roots_path": (self.path("roots.pem")),
                    "network_id": (self.chain.network_id().to_string()),
                    "chain_id": (self.chain.chain_id().to_owned()),
                    "directory_path": (self.path(&format!("{name}.archive"))),
                    "state_path": (self.path(&format!("{name}.state"))),
                    "pins_path": (self.path(&format!("{name}.pins"))),
                    "poll_secs": 1
                }
            }),
        );
    }

    fn relay(&mut self, id: [u8; 32]) -> &mut Relay {
        self.relays.iter_mut().find(|relay| relay.id == id).unwrap()
    }

    /// Certify `names` with the keys in `issuer` and build their snapshot.
    fn issue(&self, tag: &str, issuer: &str, names: &[&str]) -> String {
        let relays: Vec<Value> = RELAYS
            .iter()
            .zip(&self.relays)
            .zip(ADDRESSES)
            .filter(|(((name, _), _), _)| names.contains(name))
            .map(|(((name, roles), relay), address)| {
                json!({
                    "name": (*name),
                    "identity": (self.path(&format!("{name}.public.json"))),
                    "roles": (roles.iter().map(ToString::to_string).collect::<Vec<_>>()),
                    "guard_weight": 100,
                    "bandwidth_bytes_per_sec": 1_000_000,
                    "reputation_weight": 100,
                    "endpoints": [{
                        "quic_multiaddr": (format!("/ip4/{address}/udp/{}/quic", relay.port)),
                        "tls_server_name": (format!("{name}.example")),
                        "tls_certificate": (self.path(&format!("{name}.crt"))),
                        "tags": ["private-read"]
                    }]
                })
            })
            .collect();
        let request = format!("{tag}.relays.json");
        self.write_json(
            &request,
            &json!({ "valid_for_secs": 3600, "relays": relays }),
        );
        let certificates = self.root.join(format!("{tag}.certificates"));
        directory(&[
            "issue",
            "--config",
            &self.path(&request),
            "--issuer-keys",
            &self.path(issuer),
            "--out-dir",
            certificates.to_str().unwrap(),
        ]);
        let snapshot = format!("{tag}.snapshot");
        directory(&[
            "build",
            "--config",
            certificates.join("build.json").to_str().unwrap(),
            "--out",
            &self.path(&snapshot),
        ]);
        snapshot
    }

    /// Propose the head of `snapshot`, commit its parameter and collect the evidence.
    fn publish(
        &mut self,
        tag: &str,
        snapshot: String,
        names: &[&str],
        previous: Option<&Publication>,
    ) -> Publication {
        let at = now();
        let asset = AssetDefinitionId::derive_from_components(
            DomainId::try_new("sora", "universal").unwrap(),
            "xor".parse().unwrap(),
        );
        let topology: Vec<Value> = RELAYS
            .iter()
            .zip(&self.relays)
            .enumerate()
            .filter(|(_, ((name, _), _))| names.contains(name))
            .map(|(index, ((name, roles), relay))| {
                let bond = roles.contains(&"exit").then(|| RelayBondLedgerEntryV1 {
                    relay_id: relay.id,
                    bonded_amount: "20".parse().unwrap(),
                    bond_asset_id: asset.clone(),
                    bonded_since_unix: 1,
                    exit_capable: true,
                });
                json!({
                    "relay_id_hex": (hex::encode(relay.id)),
                    "operator": (format!("{name}-operator")),
                    "hosting": (format!("{name}-hosting")),
                    "asn": (64_000 + index as u64),
                    "bond": bond
                })
            })
            .collect();
        let bonds = RelayBondPolicyV1 {
            minimum_exit_bond: "10".parse().unwrap(),
            bond_asset_id: asset,
            uptime_floor_per_mille: 900,
        };
        let config = format!("{tag}.head.json");
        self.write_json(
            &config,
            &json!({
                "network_id": (self.chain.network_id().to_string()),
                "read_puzzle": {
                    "memory_kib": (iroha_crypto::soranet::puzzle::MIN_MEMORY_KIB),
                    "time_cost": 1,
                    "lanes": 1,
                    "difficulty": 1,
                    "min_ttl_secs": 30,
                    "max_future_skew_secs": 300
                },
                "bonds": bonds,
                "relays": topology
            }),
        );
        let digest = hex::encode(compute_snapshot_digest(&self.read(&snapshot)));
        let (head, proposal) = (format!("{tag}.head"), format!("{tag}.proposal.json"));
        let mut arguments = [
            ("--config", self.path(&config)),
            ("--snapshot", self.path(&snapshot)),
            ("--expected-snapshot-digest", digest),
            ("--out", self.path(&head)),
            ("--proposal", self.path(&proposal)),
        ]
        .to_vec();
        match previous {
            Some(previous) => arguments.extend([
                ("--committed", previous.commitment.clone()),
                ("--previous-head", self.path(&previous.head)),
                ("--previous-snapshot", self.path(&previous.snapshot)),
            ]),
            None => arguments.push(("--committed", "none".to_owned())),
        }
        let mut line = vec!["head"];
        for (option, value) in &arguments {
            line.extend([*option, value.as_str()]);
        }
        directory(&line);

        let mut parameters = Parameters::default();
        let proposal = json::from_slice::<Parameter>(&self.read(&proposal)).unwrap();
        parameters.set_parameter(proposal);
        let world = WorldStateSnapshotV1 {
            schema_hash: ironwood_world_schema_v1(),
            entries: vec![WorldStateSnapshotEntryV1 {
                field_id: "world.parameters".into(),
                kind: WorldStateElementKindV1::Cell,
                key_hash: None,
                value_hash: world_state_value_hash_v1(&parameters).unwrap(),
            }],
        };
        let next = self.chain.next_header();
        let header = BlockHeader::new(next.height(), next.prev_block_hash(), None, now() * 1000, 0);
        let block = self.chain.block_with_submitted_work(header);
        self.chain
            .certify_with_world_root(block, world.root().unwrap());
        let approved = DirectoryHead::decode(&self.read(&head)).unwrap();
        let bytes = self.read(&snapshot);
        let evidence =
            DirectoryEvidence::new(next.height().get(), &world, parameters, &approved, bytes)
                .unwrap();
        Publication {
            checkpoint: self.chain.checkpoint(),
            evidence: evidence.encode().unwrap(),
            commitment: hex::encode(approved.commitment().unwrap()),
            head,
            snapshot,
            at,
        }
    }

    fn archive(&self, name: &str) -> DirectoryArchive {
        DirectoryArchive::open(
            self.root.join(format!("{name}.archive")),
            self.chain.network_id(),
            self.chain.chain_id(),
        )
        .unwrap()
    }

    /// What `private-read update` does once it has verified the certificates.
    fn record(&self, name: &str, publication: &Publication) {
        let evidence = DirectoryEvidence::decode(&publication.evidence).unwrap();
        self.archive(name)
            .record(&publication.checkpoint, evidence, now() as i64)
            .unwrap();
    }

    fn record_for_relays(&self, publication: &Publication) {
        for relay in &self.relays {
            self.record(relay.name, publication);
        }
    }

    fn reader(&self, name: &str) -> Reader {
        let roots = tls_roots(&self.read("roots.pem")).unwrap();
        let open = NonZeroUsize::new(64).unwrap();
        Reader {
            state: PrivateReader::open(
                self.root.join(format!("{name}.reader")),
                self.archive(name),
                NonZeroUsize::MIN,
            )
            .unwrap(),
            connector: ReadConnector::new(local::outbound(), roots, NonZeroUsize::MIN, open)
                .unwrap(),
            guards: Mutex::default(),
        }
    }
}

impl Relay {
    fn start(&mut self) -> Result<(), String> {
        let config = RelayConfig::load(&self.config).map_err(|error| error.to_string())?;
        let service = loopback::start(&config, Arc::clone(&self.metrics));
        self.service = Some(service.map_err(|error| error.to_string())?);
        Ok(())
    }

    async fn stop(&mut self) {
        self.service.take().unwrap().stop().await;
    }
}

struct Reader {
    state: PrivateReader,
    connector: ReadConnector,
    /// Relays that this reader has dialed.
    guards: Mutex<Vec<[u8; 32]>>,
}

impl Reader {
    /// Read the object, calling `dialed` with the number of each connected circuit.
    async fn read(
        &mut self,
        object: &PinnedObject,
        dialed: impl Fn(usize) + Sync,
    ) -> io::Result<()> {
        let plan = single_file_plan(&object.manifest, &object.plan).unwrap();
        let (connector, guards, dialed) = (&self.connector, &self.guards, &dialed);
        guards.lock().unwrap().clear();
        let config =
            OrchestratorConfig::default().with_transport_policy(TransportPolicy::SoranetStrict);
        let content = self
            .state
            .read(&config, &plan, object.id, |target| async move {
                let count = {
                    let mut guards = guards.lock().unwrap();
                    guards.push(target.relay_id);
                    guards.len()
                };
                let stream = connector.connect(target, no_lookup).await?;
                dialed(count);
                Ok(stream)
            })
            .await?;
        assert!(content == object.payload, "a read returned other bytes");
        Ok(())
    }

    fn guards(&self) -> Vec<[u8; 32]> {
        self.guards.lock().unwrap().clone()
    }

    /// Read until the outcome is as expected, because relays poll for a new directory.
    async fn until(&mut self, object: &PinnedObject, success: bool, step: &str) {
        let end = Instant::now() + PATIENCE;
        loop {
            let result = self.read(object, |_| ()).await;
            if result.is_ok() == success {
                return;
            }
            assert!(Instant::now() < end, "{step}: {result:?}");
            sleep(Duration::from_millis(200)).await;
        }
    }
}

/// Certified private-read endpoints have addresses, so no resolver learns of a circuit.
fn no_lookup(name: String) -> Ready<io::Result<Vec<IpAddr>>> {
    panic!("lookup of {name}")
}

async fn later_than(second: u64) {
    while now() <= second {
        sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_survive_a_rotation_a_revocation_and_a_restart() {
    let names: Vec<_> = RELAYS.iter().map(|(name, _)| *name).collect();
    let mut site = Site::new();
    let first = site.publish("first", site.first.clone(), &names, None);
    site.record_for_relays(&first);
    for relay in &mut site.relays {
        relay.start().unwrap();
    }
    site.record("alice", &first);
    let mut alice = site.reader("alice");
    alice.until(&site.object, true, "first directory").await;
    let guard = alice.guards()[0];

    // The shipped rotation reissues every certificate under new issuer keys.
    later_than(first.at).await;
    let digest = hex::encode(compute_snapshot_digest(&site.read(&first.snapshot)));
    directory(&[
        "rotate",
        "--snapshot",
        &site.path(&first.snapshot),
        "--expected-snapshot-digest",
        &digest,
        "--out",
        &site.path("second.snapshot"),
        "--keys-out",
        &site.path("rotated"),
    ]);
    let second = site.publish("second", "second.snapshot".into(), &names, Some(&first));
    site.record_for_relays(&second);
    // Relays follow a publication before its readers do.
    site.record("canary", &second);
    let mut canary = site.reader("canary");
    canary.until(&site.object, true, "second directory").await;
    // The rotation withdraws the old issuer, so the relays end the first circuit. The reader
    // repeats it under the new directory, and the next one follows. All use the same guard.
    alice
        .read(&site.object, |count| {
            if count == 1 {
                site.record("alice", &second);
            }
        })
        .await
        .unwrap();
    assert_eq!(alice.guards(), [guard; 3]);

    // The third publication withdraws the reader's guard. A reader that has not heard of
    // it fails at that guard and goes nowhere else.
    later_than(second.at).await;
    let revoked = site.relay(guard).name;
    let rest: Vec<_> = names
        .iter()
        .copied()
        .filter(|name| *name != revoked)
        .collect();
    let snapshot = site.issue("third", "rotated", &rest);
    let third = site.publish("third", snapshot, &rest, Some(&second));
    site.record_for_relays(&third);
    alice.until(&site.object, false, "revoked guard").await;
    assert!(alice.guards().iter().all(|dialed| *dialed == guard));
    site.record("alice", &third);
    alice.until(&site.object, true, "third directory").await;
    let next = alice.guards()[0];
    assert_ne!(next, guard);

    // An orderly stop lets the admitted circuit finish. Nothing new is admitted.
    let admitted = Notify::new();
    let object = PinnedObject::new(&site.object.payload);
    let relay = site.relay(next);
    let (read, ()) = tokio::join!(
        alice.read(&object, |count| {
            if count == 2 {
                admitted.notify_one();
            }
        }),
        async {
            admitted.notified().await;
            relay.stop().await;
        }
    );
    read.unwrap();
    assert!(alice.read(&object, |_| ()).await.is_err());

    // A restarted relay continues with its spent tickets, or not at all.
    let name = site.relay(next).name;
    let ledger = site.root.join(format!("{name}.state")).join("tickets.nrt");
    let spent = std::fs::read(&ledger).unwrap();
    std::fs::remove_file(&ledger).unwrap();
    let refused = site.relay(next).start().unwrap_err();
    assert!(refused.contains("ticket ledger"), "{refused}");
    PrivateDirectory::open(ledger.parent().unwrap())
        .unwrap()
        .write_atomic("tickets.nrt", &spent, PublishMode::CreateNew)
        .unwrap();
    let end = Instant::now() + PATIENCE;
    // The transport may release the port a moment after the service has stopped.
    while let Err(error) = site.relay(next).start() {
        assert!(Instant::now() < end, "{error}");
        sleep(Duration::from_millis(100)).await;
    }
    alice.until(&object, true, "restarted relay").await;
    assert!(alice.guards().iter().all(|dialed| *dialed == next));

    let counted = site.relay(next).metrics.snapshot();
    assert!(counted.completed > 0);
    for relay in &mut site.relays {
        relay.stop().await;
    }
}

fn client(roots: &[u8], alpn: &[u8]) -> quinn::ClientConfig {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(tls_roots(roots).unwrap())
        .with_no_client_auth();
    tls.alpn_protocols = vec![alpn.to_vec()];
    quinn::ClientConfig::new(Arc::new(QuicClientConfig::try_from(tls).unwrap()))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_listener_has_its_own_protocol_bounds_silence_and_explains_no_refusal() {
    let mut site = Site::new();
    let roots = site.read("roots.pem");
    // No directory is approved yet, so the relay may serve no role at all.
    site.relays[0].start().unwrap();
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, site.relays[0].port));
    let endpoint = Endpoint::client((Ipv4Addr::LOCALHOST, 0).into()).unwrap();
    let connect = |alpn: &'static [u8]| {
        endpoint
            .connect_with(client(&roots, alpn), address, "alpha.example")
            .unwrap()
    };

    // The general relay protocol never reaches this service.
    assert!(matches!(
        connect(SORANET_QUIC_ALPN).await,
        Err(ConnectionError::ConnectionClosed(_))
    ));

    // An unknown role, a known one without an approved directory and an incomplete frame
    // end alike.
    let mut closes = Vec::new();
    for sent in [&[0xff][..], &[0x01; 80], &[0x04, 0, 1]] {
        let connection = connect(PRIVATE_READ_ALPN).await.unwrap();
        let (mut send, _recv) = connection.open_bi().await.unwrap();
        send.write_all(sent).await.unwrap();
        send.finish().unwrap();
        let closed = tokio::time::timeout(PATIENCE, connection.closed()).await;
        closes.push(closed.unwrap());
    }
    for close in &closes {
        assert!(
            matches!(close, ConnectionError::ApplicationClosed(close)
                if close.error_code == 1_u32.into() && close.reason.is_empty()),
            "{close:?}"
        );
    }

    // Silent clients of one network share its eight places. The ninth waits for none.
    let end = Instant::now() + PATIENCE;
    let mut silent: Vec<Connection> = Vec::new();
    while silent.len() < 8 {
        // The places of the connections above may be released only now.
        let more = join_all((silent.len()..8).map(|_| connect(PRIVATE_READ_ALPN))).await;
        silent.extend(more.into_iter().flatten());
        assert!(Instant::now() < end, "eight places were never free");
    }
    let refused = || site.relays[0].metrics.snapshot().refused;
    let before = refused();
    assert!(matches!(
        connect(PRIVATE_READ_ALPN).await,
        Err(ConnectionError::ConnectionClosed(_))
    ));
    // The first message of a client takes two packets. The relay forgets a client that it has
    // refused, so it refuses and counts a late second packet again.
    assert!(refused() > before);
    // Their time is limited, and it ends without help from them.
    for connection in &silent {
        let closed = tokio::time::timeout(PATIENCE, connection.closed()).await;
        assert!(matches!(
            closed.unwrap(),
            ConnectionError::ApplicationClosed(close) if close.error_code == 1_u32.into()
        ));
    }
    let end = Instant::now() + PATIENCE;
    while connect(PRIVATE_READ_ALPN).await.is_err() {
        assert!(Instant::now() < end, "no place was released");
        sleep(Duration::from_millis(100)).await;
    }
    site.relays[0].stop().await;
}
