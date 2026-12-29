//! Real loopback HTTP verifies published paths, exact signatures, finite bodies and deadlines.

use super::*;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::{collections::BTreeMap, io::Write as _, net::TcpListener};

fn signer() -> KeyPair {
    KeyPair::from_seed(vec![0xCA; 32], iroha_crypto::Algorithm::Ed25519)
}
fn network() -> NetworkId {
    NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
        iroha_crypto::Hash::new(b"HTTP checkpoint root"),
    ))
}
fn descriptor() -> PackageDescriptorV1 {
    PackageDescriptorV1 {
        version: 1,
        chain_id: "HTTP-checkpoint".into(),
        network_id: network(),
        height: 2,
        committed_ms: 3,
        max_chunk_bytes: 1024,
        total_bytes: 4,
        inventory_sha256: [31; 32],
    }
}

struct Reply {
    path: &'static str,
    content_type: &'static str,
    status: &'static str,
    extent: Option<u64>,
    body: Vec<u8>,
}

fn serve(replies: Vec<Reply>, token: bool) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let join = std::thread::spawn(move || {
        for reply in replies {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
                assert!(head.len() <= 16 * 1024);
            }
            let head = String::from_utf8(head).unwrap();
            let mut lines = head.split("\r\n");
            let first: Vec<_> = lines.next().unwrap().split(' ').collect();
            assert_eq!(
                first[1], reply.path,
                "published route spelling is independent of client route builder"
            );
            let method: iroha_torii::Method = first[0].parse().unwrap();
            let uri: iroha_torii::Uri = first[1].parse().unwrap();
            let headers: BTreeMap<_, _> = lines
                .filter_map(|line| line.split_once(':'))
                .map(|(key, value)| (key.to_ascii_lowercase(), value.trim().to_owned()))
                .collect();
            let len = headers
                .get("content-length")
                .map_or(0, |value| value.parse::<usize>().unwrap());
            assert!(len <= REQUEST_BYTES);
            let mut body = vec![0; len];
            socket.read_exact(&mut body).unwrap();
            assert_eq!(headers["accept-encoding"], "identity");
            assert_eq!(
                headers["accept"],
                if reply.path == "/v1/runtime/checkpoint/range" {
                    "application/octet-stream, application/json"
                } else {
                    "application/json"
                }
            );
            assert_eq!(headers.contains_key("x-api-token"), token);
            if token {
                assert_eq!(headers["x-api-token"], "test-checkpoint-token");
            }
            let key: iroha_crypto::PublicKey =
                headers["x-iroha-operator-public-key"].parse().unwrap();
            assert_eq!(&key, signer().public_key());
            let signature = iroha_crypto::ed25519_parse_signature(
                &STANDARD
                    .decode(&headers["x-iroha-operator-signature"])
                    .unwrap(),
            )
            .unwrap();
            let canonical = iroha_torii::canonical_request_message(&method, &uri, &body).unwrap();
            let mut message = b"iroha.operator.http-request.network.v1\0".to_vec();
            message.extend_from_slice(network().as_bytes());
            message.extend_from_slice(&canonical);
            message.extend_from_slice(b"\n");
            message.extend_from_slice(headers["x-iroha-operator-timestamp-ms"].as_bytes());
            message.extend_from_slice(b"\n");
            message.extend_from_slice(headers["x-iroha-operator-nonce"].as_bytes());
            signature.verify(&key, &message).unwrap();
            if method == iroha_torii::Method::POST {
                let value: norito::json::Value = norito::json::from_slice(&body).unwrap();
                assert!(value.get("inventory_sha256").is_some());
            }
            write!(
                socket,
                "HTTP/1.1 {}\r\nContent-Type: {}\r\nConnection: close\r\n",
                reply.status, reply.content_type
            )
            .unwrap();
            if let Some(extent) = reply.extent {
                write!(socket, "Content-Length: {extent}\r\n").unwrap();
            }
            socket.write_all(b"\r\n").unwrap();
            let _ = socket.write_all(&reply.body);
        }
    });
    (endpoint, join)
}

fn json_reply(path: &'static str, body: Vec<u8>) -> Reply {
    Reply {
        path,
        content_type: "application/json",
        status: "200 OK",
        extent: Some(body.len() as u64),
        body,
    }
}

#[test]
fn checkpoint_http_receiver_uses_exact_published_paths_and_signed_bodies() {
    let descriptor = descriptor();
    let artifact = ArtifactV1 {
        index: 4,
        length: 4,
        sha256: [32; 32],
    };
    let (endpoint, server) = serve(
        vec![
            json_reply(
                "/v1/runtime/checkpoint/package",
                norito::json::to_vec(&descriptor).unwrap(),
            ),
            json_reply(
                "/v1/runtime/checkpoint/artifact",
                norito::json::to_vec(&artifact).unwrap(),
            ),
            Reply {
                path: "/v1/runtime/checkpoint/range",
                content_type: "application/octet-stream",
                status: "200 OK",
                extent: Some(4),
                body: b"data".to_vec(),
            },
            Reply {
                path: "/v1/runtime/checkpoint/finish",
                content_type: "application/octet-stream",
                status: "204 No Content",
                extent: Some(0),
                body: Vec::new(),
            },
        ],
        true,
    );
    let budget = AllocationBudget::new(128 * 1024);
    let mut token = reqwest::header::HeaderValue::from_static("test-checkpoint-token");
    token.set_sensitive(true);
    let mut source = HttpCheckpointTransport::new(
        &endpoint,
        &signer(),
        network(),
        Some(token),
        &ToriiRuntimeCheckpoint::default(),
        &budget,
    )
    .unwrap();
    let original_deadline = source.deadline;
    assert_eq!(source.deadline(), Some(original_deadline));
    assert_eq!(source.descriptor().unwrap(), descriptor);
    assert_eq!(source.artifact(4).unwrap(), artifact);
    let mut output = [0; 4];
    source.read_range(4, 0, &mut output).unwrap();
    assert_eq!(&output, b"data");
    source.finish(&descriptor).unwrap();
    assert_eq!(source.deadline(), Some(original_deadline));
    server.join().unwrap();
}

#[test]
fn checkpoint_http_receiver_bounds_metadata_and_exact_ranges() {
    let budget = AllocationBudget::new(128 * 1024);
    for reply in [
        Reply {
            path: "/v1/runtime/checkpoint/package",
            content_type: "application/json",
            status: "200 OK",
            extent: Some((METADATA_BYTES + 1) as u64),
            body: Vec::new(),
        },
        Reply {
            path: "/v1/runtime/checkpoint/package",
            content_type: "application/json",
            status: "200 OK",
            extent: None,
            body: vec![b' '; METADATA_BYTES + 1],
        },
        Reply {
            path: "/v1/runtime/checkpoint/package",
            content_type: "application/octet-stream",
            status: "200 OK",
            extent: Some(0),
            body: Vec::new(),
        },
    ] {
        let (endpoint, server) = serve(vec![reply], false);
        let mut source = HttpCheckpointTransport::new(
            &endpoint,
            &signer(),
            network(),
            None,
            &ToriiRuntimeCheckpoint::default(),
            &budget,
        )
        .unwrap();
        assert!(matches!(
            source.descriptor(),
            Err(ExecutionAttemptError::Rejected(transport::Error::Invalid(
                _
            )))
        ));
        server.join().unwrap();
    }
    for (content_type, status, extent, body, io_error) in [
        (
            "application/octet-stream",
            "200 OK",
            Some(4),
            b"xx".to_vec(),
            true,
        ),
        (
            "application/octet-stream",
            "200 OK",
            Some(5),
            b"extra".to_vec(),
            false,
        ),
        (
            "application/octet-stream",
            "200 OK",
            None,
            b"extra".to_vec(),
            false,
        ),
        (
            "application/json",
            "200 OK",
            Some(4),
            b"null".to_vec(),
            false,
        ),
        (
            "application/json",
            "406 Not Acceptable",
            Some(4),
            b"null".to_vec(),
            false,
        ),
    ] {
        let (endpoint, server) = serve(
            vec![Reply {
                path: "/v1/runtime/checkpoint/range",
                content_type,
                status,
                extent,
                body,
            }],
            false,
        );
        let mut source = HttpCheckpointTransport::new(
            &endpoint,
            &signer(),
            network(),
            None,
            &ToriiRuntimeCheckpoint::default(),
            &budget,
        )
        .unwrap();
        source.pinned = Some(descriptor());
        let result = source.read_range(4, 0, &mut [0; 4]);
        if io_error {
            assert!(matches!(
                result,
                Err(ExecutionAttemptError::Rejected(transport::Error::Io(_)))
            ));
        } else {
            assert!(matches!(
                result,
                Err(ExecutionAttemptError::Rejected(transport::Error::Invalid(
                    _
                )))
            ));
        }
        server.join().unwrap();
    }
}

#[test]
fn checkpoint_http_receiver_preserves_deadline_and_original_memory_refusal() {
    let policy = ToriiRuntimeCheckpoint::default();
    let budget = AllocationBudget::new(1);
    assert!(matches!(
        HttpCheckpointTransport::new(
            "http://127.0.0.1:1",
            &signer(),
            network(),
            None,
            &policy,
            &budget
        ),
        Err(ExecutionAttemptError::Deferred(_))
    ));
    let budget = AllocationBudget::new(128 * 1024);
    for endpoint in [
        "file:///tmp/checkpoint",
        "https://user:secret@example.test",
        "https://example.test/other",
        "https://example.test/?query",
        "https://example.test/#fragment",
    ] {
        assert!(
            HttpCheckpointTransport::new(endpoint, &signer(), network(), None, &policy, &budget)
                .is_err()
        );
    }
    let mut source = HttpCheckpointTransport::new(
        "http://127.0.0.1:1",
        &signer(),
        network(),
        None,
        &policy,
        &budget,
    )
    .unwrap();
    source.deadline = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .expect("the monotonic clock is past one second");
    assert!(
        matches!(source.descriptor(), Err(ExecutionAttemptError::Rejected(transport::Error::Io(ref error))) if error.kind() == std::io::ErrorKind::TimedOut)
    );
    assert!(source.inventory().is_err());
}

#[test]
fn checkpoint_receive_api_token_requires_private_bounded_custody() {
    let directory = tempfile::Builder::new()
        .prefix(".checkpoint-token-test-")
        .tempdir_in(std::env::current_dir().unwrap())
        .unwrap();
    let private =
        iroha_fs::PrivateDirectory::open_or_create(directory.path().join("private")).unwrap();
    private
        .write_atomic(
            "token",
            b"test-checkpoint-token\n",
            iroha_fs::PublishMode::CreateNew,
        )
        .unwrap();
    let token = read_api_token(&private.path().join("token")).unwrap();
    assert!(token.is_sensitive());
    assert_eq!(token.as_bytes(), b"test-checkpoint-token");
    for (name, bytes) in [
        ("newline", b"bad\nsecond".as_slice()),
        ("space", b"bad token".as_slice()),
        ("empty", b"\n".as_slice()),
    ] {
        private
            .write_atomic(name, bytes, iroha_fs::PublishMode::CreateNew)
            .unwrap();
        assert!(read_api_token(&private.path().join(name)).is_err());
    }
    private
        .write_atomic(
            "oversized",
            &vec![b'x'; TOKEN_BYTES + 2],
            iroha_fs::PublishMode::CreateNew,
        )
        .unwrap();
    assert!(read_api_token(&private.path().join("oversized")).is_err());
    assert!(read_api_token(Path::new("relative-token")).is_err());
}

#[test]
fn checkpoint_receive_restarts_four_fresh_writers_with_independent_keys() {
    use super::super::tests::store_config;
    use iroha_core::{
        snapshot::transfer::export_checkpoint,
        sumeragi::test_chain::{CertifiedTestChain, TestChainConfig, fixture_keys},
    };

    std::thread::Builder::new()
        .stack_size(32 * 1024 * 1024)
        .spawn(|| {
            let directory = tempfile::tempdir().unwrap();
            let package = directory.path().join("export");
            let mut config = store_config(directory.path());
            let mut world = World::new();
            iroha_core::runtime::keyed_state::install_for_test(&mut world);
            let mut genesis = TestChainConfig::new(world, 1_000);
            genesis.clock_bootstrap_in_genesis = true;
            genesis.chain_id = config.common.chain.clone();
            genesis.pipeline = config.pipeline.clone();
            genesis.nexus = Some(config.nexus.clone());
            genesis.governance = Some(config.gov.clone());
            genesis.crypto = Some(config.crypto.clone());
            genesis.zk = Some(config.zk.clone());
            genesis.fraud_monitoring = config.fraud_monitoring.clone();
            config.genesis.public_key = genesis.genesis_key.public_key().clone();
            let mut chain = CertifiedTestChain::start(genesis).unwrap();
            config.genesis.expected_hash = chain.genesis().hash();
            let network = NetworkId::from_genesis_hash(config.genesis.expected_hash);
            let mut sender = config.snapshot.clone();
            sender.merkle_chunk_size_bytes = NonZeroUsize::new(1024).unwrap();
            let donor = signer();
            chain.commit(Vec::new());
            chain
                .retain_snapshot_for_transfer_test(&sender, &donor)
                .unwrap();
            chain.commit(Vec::new());
            let manifest = export_checkpoint(
                Arc::clone(chain.state()),
                &sender,
                &config.kura,
                donor.public_key(),
                2,
                &package,
            )
            .unwrap();
            drop(chain);
            drop(donor);
            let policy = &config.torii.runtime_checkpoint;
            let limits = TransferLimits {
                max_artifacts: policy.max_artifacts,
                max_total_bytes: policy.max_total_bytes,
                max_artifact_bytes: policy.max_artifact_bytes,
                chunk_bytes: policy.chunk_bytes,
            };
            let budget = AllocationBudget::new(policy.source_memory_bytes.get());
            let mut source = transport::ExportedCheckpoint::open(
                &package,
                &config.common.chain,
                network,
                limits,
                &budget,
            )
            .unwrap();
            let descriptor = source.descriptor().unwrap();
            let validators = fixture_keys();
            assert_eq!(validators.len(), 4);
            for (index, key) in validators.into_iter().enumerate() {
                let output = directory.path().join(format!("receiver-{index}"));
                let received = transport::receive_checkpoint(
                    &mut source,
                    &descriptor,
                    &config.common.chain,
                    network,
                    limits,
                    &budget,
                    &output,
                )
                .unwrap();
                let mut local = config.clone();
                local.common.key_pair = key.clone();
                local.common.peer = iroha_model_base::peer::Peer::new(
                    config.common.peer.address().clone(),
                    key.public_key().clone(),
                );
                local.snapshot.mode = SnapshotMode::ReadWrite;
                local.snapshot.verification_public_key = None;
                local.snapshot.signing_private_key = None;
                local.snapshot.merkle_chunk_size_bytes = NonZeroUsize::new(2048 << index).unwrap();
                local.pipeline.workers = index + 1;
                local.pipeline.stateless_cache_cap = 32 << index;
                local.gov.debug_trace_pipeline = !config.gov.debug_trace_pipeline;
                local.nexus.storage.budget_enforce_interval_blocks = 23 + index as u64;
                let signing_key = snapshot_signing_key(&local).unwrap();
                if index == 0 {
                    // An authenticated transfer never overrides independently supplied
                    // network policy. Even an intact donor signature cannot authorize drift.
                    let mut gov = local.clone();
                    gov.gov.window_span += 1;
                    let mut oracle = local.clone();
                    oracle.oracle.history_depth =
                        NonZeroUsize::new(local.oracle.history_depth.get() + 1).unwrap();
                    let mut nexus = local.clone();
                    nexus.nexus.axt.max_clock_skew_ms += 1;
                    for mismatch in [&gov, &oracle, &nexus] {
                        let error = prepare_received_snapshot(
                            mismatch,
                            &output,
                            &received,
                            Some(&signing_key),
                        )
                        .err()
                        .expect("the cold State must detect the changed network policy");
                        let rendered = format!("{error:?}");
                        assert!(
                            rendered.contains("keyed State restored at height 2"),
                            "{rendered}"
                        );
                        assert!(rendered.contains("governance, oracle, Nexus"), "{rendered}");
                        assert!(!output.join("snapshots/generations").exists());
                        received.revalidate().unwrap();
                    }
                    // A refused original read cannot authorize an installation. Retrying the same
                    // sealed package with a funded pool needs no transfer or publisher secret.
                    let mut constrained = local.clone();
                    constrained.snapshot.max_read_buffer_bytes = NonZeroUsize::MIN;
                    assert!(
                        prepare_received_snapshot(
                            &constrained,
                            &output,
                            &received,
                            Some(&signing_key),
                        )
                        .is_err()
                    );
                    assert!(!output.join("snapshots/generations").exists());
                    received.revalidate().unwrap();
                    let mut reader = config.clone();
                    reader.snapshot.mode = SnapshotMode::Readonly;
                    let readonly =
                        prepare_received_snapshot(&reader, &output, &received, None).unwrap();
                    assert_eq!(
                        readonly.restart_verification_key,
                        manifest.snapshot_verification_key
                    );
                    assert_eq!(readonly.restart_merkle_chunk_size_bytes, 1024);
                    assert!(!output.join("snapshots/generations").exists());
                }
                let report =
                    prepare_received_snapshot(&local, &output, &received, Some(&signing_key))
                        .unwrap();
                assert_eq!(
                    report.transfer.snapshot_verification_key,
                    manifest.snapshot_verification_key
                );
                assert_eq!(&report.restart_verification_key, key.public_key());
                assert_ne!(
                    report.restart_verification_key,
                    manifest.snapshot_verification_key
                );
                assert_eq!(report.restart_merkle_chunk_size_bytes, 2048 << index);
                assert_eq!(report.replay.start.height, 2);
                assert_eq!(report.replay.replayed_to, 3);
                assert_eq!(report.replay.outcome, OUTCOME_MATCHED);
                norito::json::to_json(&report).unwrap();
            }
        })
        .unwrap()
        .join()
        .unwrap_or_else(|failure| std::panic::resume_unwind(failure));
}

#[test]
fn checkpoint_receive_checks_local_restart_configuration_before_delivery() {
    let directory = tempfile::tempdir().unwrap();
    let mut config = super::super::tests::store_config(directory.path());
    let output = directory.path().join("receiver");
    for (mode, reason) in [
        (SnapshotMode::Disabled, "require snapshot restoration"),
        (SnapshotMode::ReadWrite, "signing key does not match"),
    ] {
        config.snapshot.mode = mode;
        config.snapshot.signing_private_key = None;
        config.snapshot.verification_public_key = Some(signer().public_key().clone());
        let error = run_runtime_checkpoint_receive(&config, "invalid", None, &output, None)
            .expect_err("a non-startable receiver must refuse before contacting the source");
        assert!(format!("{error:?}").contains(reason), "{error:?}");
        assert!(!output.exists());
    }
}

#[test]
fn checkpoint_receive_keeps_independent_root_pins_before_opening_any_store() {
    let directory = tempfile::tempdir().unwrap();
    let config = super::super::tests::store_config(directory.path());
    let manifest = CheckpointTransferV1 {
        version: 1,
        chain_id: config.common.chain.clone(),
        network_id: NetworkId::from_genesis_hash(config.genesis.expected_hash),
        height: 0,
        block_hash: config.genesis.expected_hash,
        published_state_root: iroha_data_model::sumeragi_finality::KeyedStateRoot([0; 32]),
        snapshot_verification_key: signer().public_key().clone(),
    };
    let output = directory.path().join("unopened");
    assert!(authenticate_received(&config, &output, &manifest).is_err());
    assert!(!output.exists());
    let mut foreign = manifest;
    foreign.height = 2;
    foreign.network_id = network();
    assert!(authenticate_received(&config, &output, &foreign).is_err());
    assert!(!output.exists());
}

#[test]
fn checkpoint_receive_refuses_a_substituted_genesis_authority_even_with_the_exact_hash() {
    use super::super::tests::{populate_store, store_config, tree};

    let directory = tempfile::tempdir().unwrap();
    let mut config = store_config(directory.path());
    populate_store(&config, 3);
    let before = tree(directory.path());
    // Match the fixture's exact genesis hash and H2 to isolate the authority check.
    // This must fail before considering any snapshot claim or starting replay.
    let source = open_store_read_only(&config).unwrap();
    config.genesis.expected_hash = source.get_block_hash(NonZeroUsize::MIN).unwrap();
    config.genesis.public_key = signer().public_key().clone();
    let manifest = CheckpointTransferV1 {
        version: 1,
        chain_id: config.common.chain.clone(),
        network_id: NetworkId::from_genesis_hash(config.genesis.expected_hash),
        height: 2,
        block_hash: source
            .get_block_hash(NonZeroUsize::new(2).unwrap())
            .unwrap(),
        published_state_root: iroha_data_model::sumeragi_finality::KeyedStateRoot([0; 32]),
        snapshot_verification_key: config.genesis.public_key.clone(),
    };
    drop(source);
    let error = authenticate_received(&config, directory.path(), &manifest)
        .expect_err("the snapshot signer cannot replace the original genesis authority");
    assert!(format!("{error:?}").contains("does not match configured genesis.public_key"));
    assert_eq!(tree(directory.path()), before);
}
