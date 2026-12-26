//! Endpoint policy, bounded tip recovery and concurrent native-read scheduling.

use super::*;
use iroha::config::Config;
use iroha_crypto::{Hash, HashOf, KeyPair};
use std::sync::{
    Arc, Barrier,
    atomic::{AtomicUsize, Ordering},
};

fn peer(seed: u8) -> PeerId {
    PeerId::new(
        KeyPair::from_seed(vec![seed; 32], Algorithm::BlsNormal)
            .public_key()
            .clone(),
    )
}

fn client(network_id: NetworkId, endpoint: &str) -> Client {
    client_with_transport(network_id, endpoint, None)
}

fn client_with_transport(
    network_id: NetworkId,
    endpoint: &str,
    transport: Option<Arc<dyn iroha::http::HttpTransport>>,
) -> Client {
    let key = KeyPair::from_seed(vec![83; 32], Algorithm::Ed25519);
    let table = toml::toml! {
        chain = "http-finality"
        network_id = (network_id.to_string())
        torii_url = endpoint
        [account]
        chain_discriminant = 753
        public_key = (key.public_key().to_string())
        private_key = (iroha_crypto::ExposedPrivateKey(key.private_key().clone()).to_string())
    };
    let builder = Client::builder(Config::load_table("http-tests.toml", table).unwrap());
    let builder = if let Some(transport) = transport {
        builder.http_transport(transport)
    } else {
        builder
    };
    builder.build().unwrap()
}

#[test]
fn endpoint_policy_only_allows_https_or_numeric_loopback() {
    for endpoint in [
        "https://parent.example/",
        "https://parent.example/peer/2/",
        "http://127.0.0.1:18080/",
        "http://[::1]:18080/",
    ] {
        validate_endpoint(&endpoint.parse().unwrap()).unwrap();
    }
    for endpoint in [
        "http://parent.example/",
        "http://localhost/",
        "https://secret@parent.example/",
        "https://parent.example/?secret=value",
        "https://parent.example/#fragment",
        "https://parent.example/no-slash",
        "ftp://parent.example/",
    ] {
        assert!(validate_endpoint(&endpoint.parse().unwrap()).is_err());
    }
}

#[test]
fn generated_discovery_preserves_the_height_selector_under_caller_decode_limits() {
    let native = iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture::new();
    let network = native.network_id();
    let hint = NonZeroU64::new(7).unwrap();
    let new = || {
        HttpFinalitySource::new(
            network,
            hint,
            vec![client(network, "https://parent.example/")],
            vec![],
            Instant::now() + Duration::from_secs(10),
            iroha_data_model::block::consensus::SumeragiRootScope::Global,
        )
        .unwrap()
    };
    let ordinary = new();
    let metered = new();
    assert_eq!(ordinary.at_durable_tip().initial_height, None);
    let limits = norito::canonical_decode_limits(1024);
    norito::with_decode_limits_scope(limits, || {
        assert_eq!(metered.at_durable_tip().initial_height, Some(hint));
    });
}

#[test]
fn constructor_binds_distinct_ml_dsa_peers_without_dispatch() {
    let native =
        iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture::start_pq(
            "ml-dsa-http",
        );
    let network = native.network_id();
    let proof = client(network, "https://parent.example/");
    let peers = native
        .genesis_proof()
        .committee
        .iter()
        .map(|validator| (PeerId::new(validator.public_key.clone()), proof.clone()))
        .collect::<Vec<_>>();
    let build = |bindings| {
        HttpFinalitySource::new(
            network,
            NonZeroU64::new(1).unwrap(),
            vec![proof.clone()],
            bindings,
            Instant::now() + Duration::from_secs(5),
            native.root_scope(),
        )
    };
    let source = build(peers.clone()).unwrap();
    assert_eq!(source.peers.len(), peers.len());
    for (peer, _) in &peers {
        assert!(source.peers.contains_key(peer));
    }
    assert!(matches!(
        build(vec![peers[0].clone(), peers[0].clone()]),
        Err(HttpFinalityError::Invalid("committee endpoint identity"))
    ));
}

#[test]
fn constructor_binds_network_and_distinct_bls_peers_without_dispatch() {
    let native = iroha_data_model::testing::native_finality::NativeFinalityFixture::start(
        "http-scope-fixture",
    );
    let root_scope = native.root_scope();
    let network = native.network_id();
    let proof = client(network, "https://parent.example/");
    let peers = vec![(peer(21), proof.clone()), (peer(22), proof.clone())];
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut source = HttpFinalitySource::new(
        network,
        NonZeroU64::new(2).unwrap(),
        vec![proof.clone()],
        peers.clone(),
        deadline,
        root_scope,
    )
    .unwrap();
    assert_eq!(source.root_scope, root_scope);
    assert_eq!(
        source.latest_attestation(&peer(23), &[1; 32]).unwrap_err(),
        HttpFinalityError::MissingPeer
    );
    assert_eq!(
        source.latest_attestation(&peer(21), &[0; 32]).unwrap_err(),
        HttpFinalityError::Invalid("zero challenge")
    );
    assert!(source.latest_attestations(&[], &[1; 32]).is_empty());
    source.deadline = Instant::now();
    assert_eq!(
        source
            .finality_proof(NonZeroU64::new(2).unwrap())
            .unwrap_err(),
        HttpFinalityError::Deadline
    );
    for (proofs, peers) in [
        (vec![], peers.clone()),
        (
            vec![proof.clone()],
            vec![peers[0].clone(), peers[0].clone()],
        ),
        (
            vec![proof.clone()],
            vec![(
                PeerId::new(
                    KeyPair::from_seed(vec![1; 32], Algorithm::Ed25519)
                        .public_key()
                        .clone(),
                ),
                proof.clone(),
            )],
        ),
        (
            vec![proof.clone()],
            vec![(
                peer(21),
                client(
                    NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
                        b"foreign",
                    ))),
                    "https://parent.example/",
                ),
            )],
        ),
        (
            vec![client(network, "http://parent.example/")],
            peers.clone(),
        ),
        (
            vec![proof.clone(); MAX_OBSERVATION_PEERS + 1],
            peers.clone(),
        ),
    ] {
        assert!(
            HttpFinalitySource::new(
                network,
                NonZeroU64::new(2).unwrap(),
                proofs,
                peers,
                deadline,
                root_scope
            )
            .is_err()
        );
    }
    assert!(
        HttpFinalitySource::new(
            network,
            NonZeroU64::new(2).unwrap(),
            vec![proof],
            peers,
            Instant::now(),
            root_scope
        )
        .is_err()
    );
}

#[test]
fn only_typed_progress_retries_and_every_attempt_shares_one_deadline() {
    let start = NonZeroU64::new(2);
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut heights = vec![];
    let result = read_tip(start, deadline, |height| {
        let height = height.expect("fixed height");
        heights.push(height.get());
        if height.get() == 2 {
            Err(TipRead::Progress {
                applied: 8,
                status: 7,
            })
        } else {
            Ok(8)
        }
    })
    .unwrap();
    assert_eq!(result, 8);
    assert_eq!(heights, [2, 8]);
    let mut calls = 0;
    assert_eq!(
        read_tip::<()>(start, deadline, |_| {
            calls += 1;
            Err(TipRead::Failed)
        }),
        Err(HttpFinalityError::Read)
    );
    assert_eq!(calls, 1);
    assert_eq!(
        read_tip::<()>(start, deadline, |_| Err(TipRead::Progress {
            applied: 0,
            status: 1
        })),
        Err(HttpFinalityError::Read)
    );
    calls = 0;
    assert_eq!(
        read_tip::<()>(start, deadline, |height| {
            calls += 1;
            Err(TipRead::Progress {
                applied: height.expect("fixed height").get() + 1,
                status: 2,
            })
        }),
        Err(HttpFinalityError::MovingTip)
    );
    assert_eq!(calls, MAX_TIP_ATTEMPTS);
    assert_eq!(
        read_tip::<()>(start, Instant::now(), |_| panic!(
            "elapsed reads cannot dispatch"
        )),
        Err(HttpFinalityError::Deadline)
    );
    let expired = Instant::now() + Duration::from_millis(5);
    assert_eq!(
        read_tip(start, expired, |_| {
            std::thread::sleep(Duration::from_millis(10));
            Ok(())
        }),
        Err(HttpFinalityError::Deadline)
    );
}

#[test]
fn latest_retries_keep_the_durable_selector_and_original_attempt_limit() {
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut reads = 0;
    let result = read_tip(None, deadline, |height| {
        assert_eq!(height, None);
        reads += 1;
        if reads == 1 {
            Err(TipRead::Progress {
                applied: 40,
                status: 41,
            })
        } else {
            Ok(41)
        }
    });
    assert_eq!(result, Ok(41));
    assert_eq!(reads, 2);
    reads = 0;
    assert_eq!(
        read_tip::<()>(None, deadline, |height| {
            assert_eq!(height, None);
            reads += 1;
            Err(TipRead::Progress {
                applied: 40,
                status: 41,
            })
        }),
        Err(HttpFinalityError::MovingTip)
    );
    assert_eq!(reads, MAX_TIP_ATTEMPTS);
}

#[test]
fn unchanged_latest_mismatch_waits_one_round_trip_before_trying_again() {
    let mut reads = 0;
    let mut second_response = None;
    let result = read_tip(None, Instant::now() + Duration::from_secs(5), |height| {
        assert!(height.is_none());
        reads += 1;
        if reads == 3 {
            let returned: Instant = second_response.unwrap();
            assert!(returned.elapsed() >= Duration::from_millis(8));
            return Ok(42);
        }
        if reads == 2 {
            std::thread::sleep(Duration::from_millis(8));
            second_response = Some(Instant::now());
        }
        Err(TipRead::Progress {
            applied: 41,
            status: 42,
        })
    });
    assert_eq!(result, Ok(42));
    assert_eq!(reads, 3);
}

#[test]
fn concurrent_reads_overlap_peers_preserve_order_and_join_before_returning() {
    let barrier = Arc::new(Barrier::new(MAX_CONCURRENT_PEERS));
    let finished = AtomicUsize::new(0);
    let values = (0..MAX_CONCURRENT_PEERS).collect::<Vec<_>>();
    let results = concurrent_reads(&values, |value| {
        barrier.wait();
        finished.fetch_add(1, Ordering::SeqCst);
        Ok(*value)
    });
    assert_eq!(
        results,
        values.iter().map(|value| Ok(*value)).collect::<Vec<_>>()
    );
    assert_eq!(finished.load(Ordering::SeqCst), values.len());
    assert_eq!(
        concurrent_reads(&[1, 2, 3], |value| if *value == 2 {
            Err(HttpFinalityError::Read)
        } else {
            Ok(*value)
        }),
        vec![Ok(1), Err(HttpFinalityError::Read), Ok(3)]
    );
    assert_eq!(
        concurrent_reads(&[1], |_| -> Result<(), HttpFinalityError> {
            panic!("joined worker failure")
        }),
        vec![Err(HttpFinalityError::Worker)]
    );
}

#[derive(Debug)]
struct CertifiedTipTransport {
    proof: iroha_data_model::sumeragi_finality::SumeragiFinalityProof,
    paths: std::sync::Mutex<Vec<String>>,
}
impl iroha::http::HttpTransport for CertifiedTipTransport {
    fn send_blocking(
        &self,
        request: iroha::http::TransportRequest,
    ) -> color_eyre::eyre::Result<iroha::http::Response<Vec<u8>>> {
        let path = request.url.path();
        self.paths.lock().unwrap().push(path.to_owned());
        let (bytes, media) = if path == "/status" {
            let status = iroha_torii_shared::status::Status {
                blocks: self.proof.height(),
                ..Default::default()
            };
            (norito::json::to_vec(&status).unwrap(), "application/json")
        } else if path == "/v1/node/capabilities" {
            (norito::json::to_vec(&norito::json!({
                "data_model_version": (iroha_data_model::DATA_MODEL_VERSION),
                "signed_transaction_schema_hash_hex": (hex::encode(norito::schema::identity::frame_hash::<iroha_data_model::transaction::SignedTransaction>()))
            })).unwrap(), "application/json")
        } else if path.starts_with("/v1/bridge/finality/interval/") {
            assert_eq!(
                path,
                format!("/v1/bridge/finality/interval/{0}/{0}", self.proof.height())
            );
            (
                norito::encode_canonical(&vec![self.proof.clone()]).unwrap(),
                "application/x-norito",
            )
        } else {
            assert_eq!(path, format!("/v1/bridge/finality/{}", self.proof.height()));
            (
                norito::encode_canonical(&self.proof).unwrap(),
                "application/x-norito",
            )
        };
        let mut response = iroha::http::Response::new(bytes);
        response
            .headers_mut()
            .insert("content-type", media.parse().unwrap());
        Ok(response)
    }
    fn send(&self, request: iroha::http::TransportRequest) -> iroha::http::TransportFuture<'_> {
        Box::pin(async move { self.send_blocking(request) })
    }
}

#[test]
fn certified_tip_uses_one_public_endpoint_without_claiming_peer_readiness() {
    let native = iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture::new();
    let proof = native.checkpoint().tip().clone();
    let transport = Arc::new(CertifiedTipTransport {
        proof: proof.clone(),
        paths: std::sync::Mutex::default(),
    });
    let client = client_with_transport(
        native.network_id(),
        "https://parent.example/",
        Some(transport.clone()),
    );
    let source = HttpFinalitySource::new(
        native.network_id(),
        NonZeroU64::new(1).unwrap(),
        vec![client],
        vec![],
        Instant::now() + Duration::from_secs(10),
        iroha_data_model::block::consensus::SumeragiRootScope::Global,
    )
    .unwrap();
    assert_eq!(
        source.latest_finality_proof(&peer(99), &[1; 32]).unwrap(),
        proof
    );
    assert_eq!(
        *transport.paths.lock().unwrap(),
        ["/status", "/v1/node/capabilities", "/v1/bridge/finality/2"]
    );
    assert_eq!(
        source.latest_attestation(&peer(99), &[1; 32]).unwrap_err(),
        HttpFinalityError::MissingPeer
    );
}

#[test]
fn only_unmetered_durable_tip_requests_use_the_native_interval_route() {
    let native = iroha_data_model::sumeragi_finality::test_fixtures::NativeFinalityFixture::new();
    let proof = native.checkpoint().tip().clone();
    let h = NonZeroU64::new(proof.height()).unwrap();
    let transport = Arc::new(CertifiedTipTransport {
        proof: proof.clone(),
        paths: std::sync::Mutex::new(Vec::new()),
    });
    let client = client_with_transport(
        native.network_id(),
        "http://127.0.0.1:18080/",
        Some(transport.clone()),
    );
    let source = HttpFinalitySource::new(
        native.network_id(),
        h,
        vec![client.clone()],
        vec![(peer(31), client)],
        Instant::now() + Duration::from_secs(30),
        iroha_data_model::block::consensus::SumeragiRootScope::Global,
    )
    .unwrap();
    assert!(source.finality_interval(h, h).is_none());
    let source = source.at_durable_tip();
    let limits = norito::canonical_decode_limits(1024);
    assert!(norito::with_decode_limits_scope(limits, || source.finality_interval(h, h)).is_none());
    assert!(transport.paths.lock().unwrap().is_empty());
    assert_eq!(source.finality_interval(h, h).unwrap(), vec![proof]);
    assert_eq!(
        transport.paths.lock().unwrap().as_slice(),
        [
            "/v1/node/capabilities".to_owned(),
            format!("/v1/bridge/finality/interval/{h}/{h}")
        ]
    );
}
