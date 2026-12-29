use std::{
    fs,
    path::PathBuf,
    str::FromStr,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use iroha_config::parameters::defaults as config_defaults;
use iroha_crypto::{
    Algorithm, Hash as CryptoHash, KeyPair, PublicKey,
    streaming::{
        SessionCadenceSnapshot, StreamingKeyMaterial, StreamingSessionSnapshot,
        TransportCapabilityResolutionSnapshot,
    },
};
use iroha_data_model::{domain::DomainId, events::SharedDataEvent, peer::PeerId};
use iroha_primitives::addr::SocketAddr;
use norito::{
    decode_from_bytes,
    streaming::{
        CapabilityFlags, ChunkDescriptor, EncryptionSuite, EntropyMode, FecScheme,
        FeedbackHintFrame, HpkeSuite, ManifestAnnounceFrame, ManifestV1, Multiaddr,
        PrivacyBucketGranularity, PrivacyCapabilities, PrivacyRelay, PrivacyRoute,
        PrivacyRouteUpdate, ProfileId, ReceiverReport, Resolution, SoranetAccessKind,
        SoranetChannelId, SoranetRoute, StreamMetadata, TransportCapabilityResolution,
    },
};
use tempfile::tempdir;

use super::*;

fn checked_random_keypair() -> KeyPair {
    KeyPair::try_random().expect("generate checked streaming fixture keypair")
}

fn checked_random_ed25519_keypair() -> KeyPair {
    KeyPair::try_random_with_algorithm(Algorithm::Ed25519)
        .expect("generate checked streaming Ed25519 fixture keypair")
}

#[test]
fn snapshot_temp_path_appends_suffix() {
    let base = Path::new("/var/lib/iroha/streaming.snap.norito");
    let tmp = snapshot_temp_path(base);
    assert_eq!(tmp, Path::new("/var/lib/iroha/streaming.snap.norito.tmp"));
}

#[test]
fn file_names_append_tmp_extension() {
    let provisioner = FilesystemSoranetProvisioner::new(PathBuf::from("/tmp/spool"), 0);
    let update = PrivacyRouteUpdate {
        route_id: hash_with(0xAA),
        stream_id: hash_with(0xBB),
        content_key_id: 0,
        valid_from_segment: 0,
        valid_until_segment: 0,
        exit_token: Vec::new(),
        soranet: None,
    };
    let (_, tmp_name) = provisioner.file_names(&update);
    assert!(
        tmp_name.ends_with(".norito.tmp"),
        "tmp path should append extension, got {tmp_name:?}"
    );
}

#[cfg(feature = "telemetry")]
#[test]
fn streaming_handle_exposes_telemetry_handle() {
    let metrics = Arc::new(crate::telemetry::Metrics::default());
    let telemetry = crate::telemetry::StreamingTelemetry::new(metrics, true);
    let handle = StreamingHandle::new();
    assert!(handle.telemetry_handle().is_none());

    let handle = handle.with_telemetry(telemetry);
    assert!(handle.telemetry_handle().is_some());
}

fn make_peer(key_pair: &KeyPair, port: u16) -> Peer {
    let addr = SocketAddr::from_str(&format!("127.0.0.1:{port}")).expect("valid addr");
    Peer::new(addr, key_pair.public_key().clone())
}

fn hash_with(byte: u8) -> Hash {
    let mut out = [0u8; 32];
    out.fill(byte);
    out
}

#[test]
fn stream_hash_conversion_matches_bytes() {
    let hash = CryptoHash::new(b"stream-hash");
    let bytes = stream_hash_from_crypto(&hash);
    let expected: [u8; CryptoHash::LENGTH] = hash.into();
    assert_eq!(bytes, expected);
}

fn sample_resolution() -> TransportCapabilityResolution {
    TransportCapabilityResolution {
        hpke_suite: HpkeSuite::Kyber768AuthPsk,
        use_datagram: true,
        max_segment_datagram_size: 1_200,
        fec_feedback_interval_ms: 250,
        privacy_bucket_granularity: PrivacyBucketGranularity::StandardV1,
    }
}

fn sample_manifest() -> ManifestV1 {
    ManifestV1 {
        stream_id: hash_with(0x11),
        protocol_version: 1,
        segment_number: 7,
        published_at: 1_702_000_000,
        profile: ProfileId::BASELINE,
        entropy_mode: EntropyMode::RansBundled,
        entropy_tables_checksum: Some(default_bundle_tables().checksum()),
        da_endpoint: Multiaddr::from("/ip4/127.0.0.1/udp/9000/quic"),
        chunk_root: hash_with(0x22),
        content_key_id: 42,
        nonce_salt: hash_with(0x33),
        chunk_descriptors: vec![ChunkDescriptor {
            chunk_id: 0,
            offset: 0,
            length: 1,
            commitment: hash_with(0x44),
            parity: false,
        }],
        transport_capabilities_hash: [0; 32],
        encryption_suite: EncryptionSuite::X25519ChaCha20Poly1305(hash_with(0x55)),
        fec_suite: FecScheme::Rs12_10,
        privacy_routes: Vec::new(),
        neural_bundle: None,
        audio_summary: None,
        public_metadata: StreamMetadata {
            title: "Sample Stream".into(),
            description: None,
            access_policy_id: None,
            tags: vec!["nsc".into()],
        },
        capabilities: CapabilityFlags::from_bits(0b101 | CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
        signature: [0xAA; 64],
    }
}

fn sample_domain_id(name: &str) -> DomainId {
    DomainId::try_new(name, "universal").expect("domain id")
}

fn repo_rans_tables_path() -> PathBuf {
    let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    while !dir.join("Cargo.lock").exists() {
        let parent = dir
            .parent()
            .expect("workspace root should contain Cargo.lock")
            .to_path_buf();
        dir = parent;
    }
    dir.join("codec/rans/tables/rans_seed0.toml")
}

fn bundled_codec(acceleration: actual::BundleAcceleration) -> actual::StreamingCodec {
    let mut codec = actual::StreamingCodec::from_defaults();
    codec.entropy_mode = EntropyMode::RansBundled;
    codec.bundle_width = 2;
    codec.bundle_accel = acceleration;
    codec.rans_tables_path = repo_rans_tables_path();
    codec
}

fn record_peer_capabilities(
    handle: &StreamingHandle,
    peer: &Peer,
    role: CapabilityRole,
    resolution: TransportCapabilityResolution,
    features: CapabilityFlags,
) {
    handle
        .record_transport_capabilities(peer, role, resolution)
        .expect("record transport capabilities");
    handle
        .record_negotiated_capabilities(peer, role, features)
        .expect("record negotiated capabilities");
}

#[cfg(feature = "quic")]
fn sample_capability_report(
    stream_seed: u8,
    endpoint_role: CapabilityRole,
    protocol_version: u16,
    feature_bits: CapabilityFlags,
) -> norito::streaming::CapabilityReport {
    norito::streaming::CapabilityReport {
        stream_id: hash_with(stream_seed),
        endpoint_role,
        protocol_version,
        max_resolution: Resolution::R720p,
        hdr_supported: false,
        capture_hdr: false,
        neural_bundles: Vec::new(),
        audio_caps: norito::streaming::AudioCapability {
            sample_rates: vec![48_000],
            ambisonics: false,
            max_channels: 2,
        },
        feature_bits,
        max_datagram_size: 900,
        dplpmtud: false,
    }
}

struct SnapshotRoundtripFixture {
    _directory: tempfile::TempDir,
    snapshot_path: PathBuf,
    material: StreamingKeyMaterial,
    publisher_handle: StreamingHandle,
    viewer_peer: Peer,
    resolution: TransportCapabilityResolution,
}

fn snapshot_roundtrip_fixture(
    publisher_port: u16,
    viewer_port: u16,
    session_seed: u8,
    suite_seed: u8,
) -> SnapshotRoundtripFixture {
    let directory = tempfile::tempdir().expect("create temp dir");
    let snapshot_path = directory.path().join("sessions.norito");
    let publisher_keys = checked_random_ed25519_keypair();
    let viewer_keys = checked_random_keypair();
    let publisher_peer = make_peer(&publisher_keys, publisher_port);
    let viewer_peer = make_peer(&viewer_keys, viewer_port);
    let session_id = hash_with(session_seed);
    let suite = EncryptionSuite::X25519ChaCha20Poly1305(hash_with(suite_seed));
    let resolution = sample_resolution();

    let material = StreamingKeyMaterial::new(publisher_keys.clone())
        .expect("publisher material requires ed25519");
    let encryption_key = snapshot_session_key(&material);
    let publisher_handle = StreamingHandle::with_key_material(material.clone())
        .with_snapshot_path(snapshot_path.clone())
        .with_snapshot_encryption_key(&encryption_key)
        .expect("configure snapshot encryption key");
    let viewer_handle = StreamingHandle::new()
        .with_snapshot_encryption_key(&encryption_key)
        .expect("configure viewer snapshot encryption key");

    let publisher_update = publisher_handle
        .build_key_update(
            &viewer_peer,
            CapabilityRole::Publisher,
            &KeyUpdateSpec {
                session_id,
                suite: &suite,
                protocol_version: 1,
                key_counter: 1,
            },
            publisher_keys.private_key(),
        )
        .expect("publisher key update");
    viewer_handle
        .process_control_frame(&publisher_peer, &ControlFrame::KeyUpdate(publisher_update))
        .expect("viewer processes key update");

    let viewer_update = viewer_handle
        .build_key_update(
            &publisher_peer,
            CapabilityRole::Viewer,
            &KeyUpdateSpec {
                session_id,
                suite: &suite,
                protocol_version: 1,
                key_counter: 2,
            },
            viewer_keys.private_key(),
        )
        .expect("viewer key update");
    publisher_handle
        .process_control_frame(&viewer_peer, &ControlFrame::KeyUpdate(viewer_update))
        .expect("publisher processes viewer key update");

    let negotiated = CapabilityFlags::from_bits(CapabilityFlags::FEATURE_ENTROPY_BUNDLED | 0b101);
    record_peer_capabilities(
        &publisher_handle,
        &viewer_peer,
        CapabilityRole::Publisher,
        resolution,
        negotiated,
    );
    record_peer_capabilities(
        &viewer_handle,
        &publisher_peer,
        CapabilityRole::Viewer,
        resolution,
        negotiated,
    );

    SnapshotRoundtripFixture {
        _directory: directory,
        snapshot_path,
        material,
        publisher_handle,
        viewer_peer,
        resolution,
    }
}

#[test]
fn codec_config_loads_default_bundle_tables() {
    let mut handle = StreamingHandle::new();
    let mut codec = actual::StreamingCodec::from_defaults();
    codec.rans_tables_path = repo_rans_tables_path();
    handle
        .apply_codec_config(&codec)
        .expect("default bundle tables must load");
    assert_eq!(
        handle.entropy_mode, codec.entropy_mode,
        "codec config must update entropy mode"
    );
    let expected_tables =
        load_bundle_tables_from_toml(&codec.rans_tables_path).expect("bundle tables");
    assert_eq!(
        handle.bundle_tables.precision_bits(),
        default_bundle_tables().precision_bits(),
        "handle should cache loaded bundle tables"
    );
    assert_eq!(
        handle.bundle_tables_checksum(),
        expected_tables.checksum(),
        "bundle table checksum should reflect loaded artefact"
    );
}

#[test]
fn codec_config_reports_missing_bundle_tables() {
    let mut handle = StreamingHandle::new();
    let dir = tempdir().expect("tempdir");
    let mut codec = actual::StreamingCodec::from_defaults();
    codec.rans_tables_path = dir.path().join("missing_tables.toml");
    let err = handle
        .apply_codec_config(&codec)
        .expect_err("should error for missing tables");
    match err {
        StreamingCodecConfigError::BundleTables { path, .. } => {
            assert_eq!(path, codec.rans_tables_path);
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn codec_config_rejects_bundle_width_above_tables() {
    let mut handle = StreamingHandle::new();
    let mut codec = actual::StreamingCodec::from_defaults();
    codec.rans_tables_path = repo_rans_tables_path();
    codec.entropy_mode = EntropyMode::RansBundled;
    codec.bundle_width = 5;
    let err = handle
        .apply_codec_config(&codec)
        .expect_err("width above tables should error");
    match err {
        StreamingCodecConfigError::BundleWidth {
            requested,
            available,
        } => {
            assert_eq!(requested, 5);
            assert_eq!(available, 3);
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn codec_config_sets_cpu_bundle_acceleration_capabilities() {
    let mut handle = StreamingHandle::new();
    let mut codec = actual::StreamingCodec::from_defaults();
    codec.rans_tables_path = repo_rans_tables_path();
    codec.entropy_mode = EntropyMode::RansBundled;
    codec.bundle_accel = actual::BundleAcceleration::CpuSimd;

    handle
        .apply_codec_config(&codec)
        .expect("cpu-accelerated bundled config must load");

    assert!(
        handle
            .capabilities
            .contains(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
        "bundled manifests must advertise FEATURE_ENTROPY_BUNDLED"
    );
    assert!(
        handle
            .capabilities
            .contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD),
        "cpu-accelerated manifests must advertise FEATURE_BUNDLE_ACCEL_CPU_SIMD"
    );
    assert!(
        !handle
            .capabilities
            .contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_GPU),
        "cpu-only configs must not leak GPU capability bits"
    );
}

#[test]
fn codec_config_sets_gpu_bundle_acceleration_capabilities() {
    let mut handle = StreamingHandle::new();
    let mut codec = actual::StreamingCodec::from_defaults();
    codec.rans_tables_path = repo_rans_tables_path();
    codec.entropy_mode = EntropyMode::RansBundled;
    codec.bundle_accel = actual::BundleAcceleration::Gpu;

    let result = handle.apply_codec_config(&codec);
    if !norito::streaming::BUNDLED_RANS_GPU_BUILD_AVAILABLE {
        let err = result.expect_err("cpu-only builds must reject GPU bundle acceleration");
        match err {
            StreamingCodecConfigError::BundleAccelerationUnavailable { requested } => {
                assert_eq!(requested, actual::BundleAcceleration::Gpu);
            }
            other => panic!("unexpected error: {other:?}"),
        }
        return;
    }

    result.expect("gpu-accelerated bundled config must load");

    assert!(
        handle
            .capabilities
            .contains(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
        "bundled manifests must advertise FEATURE_ENTROPY_BUNDLED"
    );
    assert!(
        handle
            .capabilities
            .contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_GPU),
        "gpu-accelerated manifests must advertise FEATURE_BUNDLE_ACCEL_GPU"
    );
    assert!(
        !handle
            .capabilities
            .contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD),
        "gpu configs must not leak CPU capability bits"
    );
}

#[test]
fn normalize_viewer_bits_reflects_handle_capabilities() {
    let mut handle = StreamingHandle::new();
    handle.entropy_mode = EntropyMode::RansBundled;
    handle.bundle_accel = actual::BundleAcceleration::CpuSimd;
    let viewer_bits = CapabilityFlags::from_bits(0);

    let normalized = handle.normalize_viewer_feature_bits(viewer_bits);

    assert!(
        normalized.contains(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
        "bundled handles must force FEATURE_ENTROPY_BUNDLED"
    );
    assert!(
        normalized.contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD),
        "bundled handles must propagate the configured acceleration bit"
    );
    assert!(
        !normalized.contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_GPU),
        "cpu handles must not leak GPU capability bits"
    );
}

#[test]
fn normalize_viewer_bits_clear_unavailable_capabilities() {
    let mut handle = StreamingHandle::new();
    handle.entropy_mode = EntropyMode::RansBundled;
    handle.bundle_accel = actual::BundleAcceleration::None;
    let viewer_bits = CapabilityFlags::from_bits(
        CapabilityFlags::FEATURE_ENTROPY_BUNDLED
            | CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD
            | CapabilityFlags::FEATURE_BUNDLE_ACCEL_GPU,
    );

    let normalized = handle.normalize_viewer_feature_bits(viewer_bits);

    assert!(
        normalized.contains(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
        "bundled handles must enforce bundled entropy capability bits"
    );
    assert!(
        !normalized.contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD),
        "handles without acceleration must strip CPU acceleration bits"
    );
    assert!(
        !normalized.contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_GPU),
        "handles without acceleration must strip GPU acceleration bits"
    );
}

fn sample_privacy_route() -> PrivacyRoute {
    PrivacyRoute {
        route_id: hash_with(0x90),
        entry: PrivacyRelay {
            relay_id: hash_with(0x91),
            endpoint: Multiaddr::from("/ip4/127.0.0.1/udp/9100/quic"),
            key_fingerprint: hash_with(0x92),
            capabilities: PrivacyCapabilities::from_bits(0b001),
        },
        exit: PrivacyRelay {
            relay_id: hash_with(0x93),
            endpoint: Multiaddr::from("/ip4/127.0.0.1/udp/9200/quic"),
            key_fingerprint: hash_with(0x94),
            capabilities: PrivacyCapabilities::from_bits(0b010),
        },
        ticket_entry: vec![0xE1, 0xE2],
        ticket_exit: vec![0xF1, 0xF2],
        expiry_segment: 1_000,
        soranet: None,
    }
}

fn streaming_route_from_privacy(route: &PrivacyRoute) -> StreamingPrivacyRoute {
    StreamingPrivacyRoute::from(route.clone())
}

#[test]
fn process_streaming_event_registers_ticket_from_ready_event() {
    let handle = StreamingHandle::new();
    let ready = sample_ticket_ready("stream-ready", 0xA0, 0xB0);
    let stream_key = stream_hash_from_crypto(ready.stream_id());
    let event = EventBox::Data(SharedDataEvent::from(DataEvent::Domain(
        DomainEvent::StreamingTicketReady(ready),
    )));

    process_streaming_event(&handle, event).expect("ready event processed");

    let tickets = handle
        .inner
        .stream_tickets
        .read()
        .expect("ticket state lock");
    assert!(tickets.contains_key(&stream_key));
}

#[test]
fn process_streaming_event_revokes_ticket() {
    let handle = StreamingHandle::new();
    let ready = sample_ticket_ready("stream-revoke", 0xC0, 0xD0);
    let stream_key = stream_hash_from_crypto(ready.stream_id());
    let ready_event = EventBox::Data(SharedDataEvent::from(DataEvent::Domain(
        DomainEvent::StreamingTicketReady(ready.clone()),
    )));
    process_streaming_event(&handle, ready_event).expect("ready event processed");
    {
        let tickets = handle
            .inner
            .stream_tickets
            .read()
            .expect("ticket state lock");
        assert!(tickets.contains_key(&stream_key));
    }

    let revoked = StreamingTicketRevoked::new(
        ready.domain().clone(),
        *ready.stream_id(),
        *ready.ticket_id(),
        *ready.ticket().nullifier(),
        17,
        [0xCC; 64],
    );
    let revoked_event = EventBox::Data(SharedDataEvent::from(DataEvent::Domain(
        DomainEvent::StreamingTicketRevoked(revoked),
    )));
    process_streaming_event(&handle, revoked_event).expect("revoked event processed");

    let tickets = handle
        .inner
        .stream_tickets
        .read()
        .expect("ticket state lock");
    assert!(!tickets.contains_key(&stream_key));
}

#[test]
fn register_stream_ticket_populates_soranet_defaults() {
    let mut handle = StreamingHandle::new();
    let config = actual::StreamingSoranet::from_defaults();
    handle.set_soranet_config(&config);

    let ready = sample_ticket_ready("stream-soranet-defaults", 0xD1, 0xE1);
    let stream_key = stream_hash_from_crypto(ready.stream_id());
    let route = streaming_route_from_privacy(&sample_privacy_route());
    handle
        .register_stream_ticket(&ready, vec![route])
        .expect("register stream ticket with defaults");

    let tickets = handle
        .inner
        .stream_tickets
        .read()
        .expect("ticket state lock");
    let state = tickets
        .get(&stream_key)
        .expect("ticket state present for stream");
    let first_route_id = state
        .order
        .first()
        .expect("route ordering populated in state");
    let stored = state
        .routes
        .get(first_route_id)
        .expect("route entry available");
    assert!(
        stored.route.soranet().is_some(),
        "expected SoraNet metadata injected via defaults"
    );
}

fn sample_ticket_ready(domain: &str, stream_seed: u8, ticket_seed: u8) -> StreamingTicketReady {
    let binding = StreamingRouteBinding::new(
        streaming_route_from_privacy(&sample_privacy_route()),
        0,
        32,
        true,
    );
    let owner_key: PublicKey =
        "ed0120CE7FA46C9DCE7EA4B125E2E36BDB63EA33073E7590AC92816AE1E861B7048B03"
            .parse()
            .expect("public key literal");
    let owner = iroha_data_model::account::AccountId::new(owner_key);
    let ticket = data_events::StreamingTicketRecord {
        ticket_id: iroha_crypto::Hash::prehashed(hash_with(ticket_seed)),
        owner,
        dsid: iroha_data_model::nexus::DataSpaceId::new(7),
        lane_id: iroha_data_model::nexus::LaneId::new(5),
        settlement_bucket: 2_048,
        start_slot: 21_000,
        expire_slot: 24_000,
        prepaid_teu: 120_000,
        chunk_teu: 64,
        fanout_quota: 12,
        key_commitment: iroha_crypto::Hash::prehashed(hash_with(ticket_seed.wrapping_add(1))),
        nonce: 42,
        contract_signature: [0x66; 64],
        commitment: iroha_crypto::Hash::prehashed(hash_with(ticket_seed.wrapping_add(2))),
        nullifier: iroha_crypto::Hash::prehashed(hash_with(ticket_seed.wrapping_add(3))),
        proof_id: hash_with(ticket_seed.wrapping_add(4)),
        issued_at: 1_701_234_567,
        expires_at: 1_701_834_567,
        policy: Some(data_events::StreamingTicketPolicy::new(
            4,
            vec!["us".into(), "jp".into()],
            Some(15_000),
        )),
        capabilities: data_events::StreamingTicketCapabilities::from_bits(
            data_events::StreamingTicketCapabilities::LIVE
                | data_events::StreamingTicketCapabilities::HDR,
        ),
    };
    StreamingTicketReady::new(
        sample_domain_id(domain),
        iroha_crypto::Hash::prehashed(hash_with(stream_seed)),
        ticket,
        vec![binding],
    )
}

fn ticket_ready_with_route(
    base: &StreamingTicketReady,
    route: StreamingPrivacyRoute,
    valid_from_segment: u64,
    valid_until_segment: u64,
    acknowledged: bool,
) -> StreamingTicketReady {
    StreamingTicketReady::new(
        base.domain().clone(),
        *base.stream_id(),
        base.ticket().clone(),
        vec![StreamingRouteBinding::new(
            route,
            valid_from_segment,
            valid_until_segment,
            acknowledged,
        )],
    )
}

fn make_privacy_relay(seed: u8, capabilities: u32) -> PrivacyRelay {
    PrivacyRelay {
        relay_id: hash_with(seed),
        endpoint: Multiaddr::from(format!("/dns/relay-{seed}.nsc/quic")),
        key_fingerprint: hash_with(seed.wrapping_add(1)),
        capabilities: PrivacyCapabilities::from_bits(capabilities),
    }
}

fn privacy_route_with_seed(route_seed: u8, expiry_segment: u64) -> PrivacyRoute {
    PrivacyRoute {
        route_id: hash_with(route_seed),
        entry: make_privacy_relay(route_seed.wrapping_add(1), 0b001),
        exit: make_privacy_relay(route_seed.wrapping_add(2), 0b010),
        ticket_entry: vec![
            route_seed,
            route_seed.wrapping_add(3),
            route_seed.wrapping_add(6),
        ],
        ticket_exit: vec![
            route_seed.wrapping_add(9),
            route_seed.wrapping_add(12),
            route_seed.wrapping_add(15),
        ],
        expiry_segment,
        soranet: None,
    }
}

fn soranet_privacy_route(route_seed: u8, expiry_segment: u64) -> PrivacyRoute {
    let mut route = privacy_route_with_seed(route_seed, expiry_segment);
    route.soranet = Some(SoranetRoute {
        channel_id: SoranetChannelId::new(hash_with(route_seed.wrapping_add(3))),
        exit_multiaddr: Multiaddr::from(format!(
            "/dns/exit-{route_seed}.soranet.example/udp/9443/quic"
        )),
        padding_budget_ms: Some(25),
        access_kind: SoranetAccessKind::Authenticated,
        stream_tag: SoranetStreamTag::NoritoStream,
    });
    route
}

fn filesystem_route_fixture() -> (tempfile::TempDir, PrivacyRelay, PrivacyRouteUpdate) {
    let directory = tempdir().expect("create temp dir");
    let exit = PrivacyRelay {
        relay_id: hash_with(0xE1),
        endpoint: Multiaddr::from("/dns/exit-relay/udp/9443/quic"),
        key_fingerprint: hash_with(0xE2),
        capabilities: PrivacyCapabilities::from_bits(0b101),
    };
    let update = PrivacyRouteUpdate {
        route_id: hash_with(0xA1),
        stream_id: hash_with(0xB2),
        content_key_id: 17,
        valid_from_segment: 4,
        valid_until_segment: 9,
        exit_token: vec![0xDE, 0xAD, 0xBE, 0xEF],
        soranet: Some(SoranetRoute {
            channel_id: SoranetChannelId::new(hash_with(0xC3)),
            exit_multiaddr: Multiaddr::from("/dns/torii/udp/9443/quic"),
            padding_budget_ms: Some(25),
            access_kind: SoranetAccessKind::Authenticated,
            stream_tag: SoranetStreamTag::NoritoStream,
        }),
    };
    (directory, exit, update)
}

#[derive(Clone, Default)]
struct TestControlTx {
    frames: Arc<Mutex<Vec<(PeerId, ControlFrame)>>>,
}

impl TestControlTx {
    fn frames(&self) -> Vec<(PeerId, ControlFrame)> {
        self.frames.lock().expect("frames lock").clone()
    }
}

impl StreamingControlTx for TestControlTx {
    fn send_control(&self, peer_id: &PeerId, frame: ControlFrame) {
        self.frames
            .lock()
            .expect("frames lock")
            .push((peer_id.clone(), frame));
    }
}

#[derive(Clone, Default)]
struct RecordingSoranetTransport {
    calls: Arc<Mutex<Vec<(PrivacyRouteUpdate, PrivacyRelay)>>>,
}

impl RecordingSoranetTransport {
    fn calls(&self) -> Vec<(PrivacyRouteUpdate, PrivacyRelay)> {
        self.calls.lock().expect("calls lock").clone()
    }

    fn wait_for_calls(&self, expected: usize, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if self.calls.lock().expect("calls lock").len() >= expected {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl SoranetRouteProvisionTx for RecordingSoranetTransport {
    fn provision_privacy_route(
        &self,
        update: &PrivacyRouteUpdate,
        exit: &PrivacyRelay,
    ) -> Result<(), SoranetTransportError> {
        self.calls
            .lock()
            .expect("calls lock")
            .push((update.clone(), exit.clone()));
        Ok(())
    }
}

#[derive(Clone)]
struct BlockingSoranetTransport {
    release_rx: Arc<Mutex<mpsc::Receiver<()>>>,
}

impl BlockingSoranetTransport {
    fn new() -> (Self, mpsc::Sender<()>) {
        let (tx, rx) = mpsc::channel();
        (
            Self {
                release_rx: Arc::new(Mutex::new(rx)),
            },
            tx,
        )
    }
}

impl SoranetRouteProvisionTx for BlockingSoranetTransport {
    fn provision_privacy_route(
        &self,
        _update: &PrivacyRouteUpdate,
        _exit: &PrivacyRelay,
    ) -> Result<(), SoranetTransportError> {
        let receiver = self.release_rx.lock().expect("release lock");
        let _ = receiver.recv();
        Ok(())
    }
}

#[test]
fn publisher_viewer_gck_roundtrip() {
    let publisher_keys = checked_random_keypair();
    let viewer_keys = checked_random_keypair();
    let publisher_peer = make_peer(&publisher_keys, 12001);
    let viewer_peer = make_peer(&viewer_keys, 12002);

    let session_id = hash_with(0x11);
    let suite = EncryptionSuite::X25519ChaCha20Poly1305(hash_with(0x22));
    let protocol_version = 1;

    let handle_publisher = StreamingHandle::new();
    let handle_viewer = StreamingHandle::new();

    let publisher_update = handle_publisher
        .build_key_update(
            &viewer_peer,
            CapabilityRole::Publisher,
            &KeyUpdateSpec {
                session_id,
                suite: &suite,
                protocol_version,
                key_counter: 1,
            },
            publisher_keys.private_key(),
        )
        .expect("publisher key update");

    let publisher_frame = ControlFrame::KeyUpdate(publisher_update.clone());
    handle_viewer
        .process_control_frame(&publisher_peer, &publisher_frame)
        .expect("viewer processes publisher KeyUpdate");

    let viewer_update = handle_viewer
        .build_key_update(
            &publisher_peer,
            CapabilityRole::Viewer,
            &KeyUpdateSpec {
                session_id,
                suite: &suite,
                protocol_version,
                key_counter: 2,
            },
            viewer_keys.private_key(),
        )
        .expect("viewer key update");

    let viewer_frame = ControlFrame::KeyUpdate(viewer_update);
    handle_publisher
        .process_control_frame(&viewer_peer, &viewer_frame)
        .expect("publisher processes viewer KeyUpdate");

    let resolution = sample_resolution();
    handle_publisher
        .record_transport_capabilities(&viewer_peer, CapabilityRole::Publisher, resolution)
        .expect("publisher records capabilities");
    handle_viewer
        .record_transport_capabilities(&publisher_peer, CapabilityRole::Viewer, resolution)
        .expect("viewer records capabilities");

    assert!(
        handle_publisher.transport_keys(viewer_peer.id()).is_some(),
        "publisher should have negotiated transport keys"
    );
    assert!(
        handle_viewer.transport_keys(publisher_peer.id()).is_some(),
        "viewer should have negotiated transport keys"
    );
    assert_eq!(
        handle_publisher.transport_capabilities_hash(viewer_peer.id()),
        Some(resolution.capabilities_hash())
    );
    assert_eq!(
        handle_viewer.transport_capabilities_hash(publisher_peer.id()),
        Some(resolution.capabilities_hash())
    );

    let gck = vec![0xAB; 32];
    let content_update = handle_publisher
        .build_content_key_update(&viewer_peer, &gck, 1, 42)
        .expect("publisher content key update");

    let publisher_gck = handle_publisher
        .latest_gck(viewer_peer.id())
        .expect("publisher stores latest gck");
    assert_eq!(publisher_gck, gck);

    let content_frame = ControlFrame::ContentKeyUpdate(content_update);
    handle_viewer
        .process_control_frame(&publisher_peer, &content_frame)
        .expect("viewer processes content key update");

    let viewer_gck = handle_viewer
        .latest_gck(publisher_peer.id())
        .expect("viewer stores latest gck");
    assert_eq!(viewer_gck, gck);

    let duplicate_err = handle_publisher
        .build_content_key_update(&viewer_peer, &gck, 1, 84)
        .expect_err("non-monotonic content key id must fail");
    assert!(matches!(duplicate_err, StreamingProcessError::Handshake(_)));
}

#[test]
fn content_key_update_requires_negotiation() {
    let handle = StreamingHandle::new();
    let publisher_keys = checked_random_keypair();
    let remote_peer = make_peer(&publisher_keys, 13000);
    let gck = vec![0x44; 32];

    let err = handle
        .build_content_key_update(&remote_peer, &gck, 1, 1)
        .expect_err("suite must be negotiated first");
    assert!(matches!(
        err,
        StreamingProcessError::Handshake(
            HandshakeError::SuiteNotNegotiated | HandshakeError::MissingTransportKeys
        )
    ));
}

#[test]
fn build_key_update_with_material_requires_config() {
    let handle = StreamingHandle::new();
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 15000);
    let suite = EncryptionSuite::X25519ChaCha20Poly1305(hash_with(0x33));
    let session_id = hash_with(0x44);
    let err = handle
        .build_key_update_with_material(
            &viewer_peer,
            CapabilityRole::Publisher,
            &KeyUpdateSpec {
                session_id,
                suite: &suite,
                protocol_version: 1,
                key_counter: 1,
            },
        )
        .expect_err("missing key material must be reported");
    assert!(matches!(err, StreamingProcessError::MissingKeyMaterial));
}

#[test]
fn build_key_update_with_material_uses_identity() {
    let publisher_keys = checked_random_ed25519_keypair();
    let viewer_keys = checked_random_keypair();
    let publisher_peer = make_peer(&publisher_keys, 15001);
    let viewer_peer = make_peer(&viewer_keys, 15002);
    let suite = EncryptionSuite::X25519ChaCha20Poly1305(hash_with(0x77));
    let session_id = hash_with(0x88);

    let material =
        StreamingKeyMaterial::new(publisher_keys.clone()).expect("ed25519 identity required");
    let publisher_handle = StreamingHandle::with_key_material(material);

    let key_update = publisher_handle
        .build_key_update_with_material(
            &viewer_peer,
            CapabilityRole::Publisher,
            &KeyUpdateSpec {
                session_id,
                suite: &suite,
                protocol_version: 1,
                key_counter: 1,
            },
        )
        .expect("publisher key update");

    let viewer_handle = StreamingHandle::new();
    let key_update_frame = ControlFrame::KeyUpdate(key_update);
    viewer_handle
        .process_control_frame(&publisher_peer, &key_update_frame)
        .expect("viewer processes key update");
}

#[test]
fn records_transport_capabilities_and_exposes_hash() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13500);
    let handle = StreamingHandle::new();
    let resolution = sample_resolution();
    let bundled = CapabilityFlags::from_bits(CapabilityFlags::FEATURE_ENTROPY_BUNDLED);
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Viewer,
        resolution,
        bundled,
    );
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Publisher,
        resolution,
        bundled,
    );
    handle
        .record_negotiated_capabilities(&viewer_peer, CapabilityRole::Viewer, bundled)
        .expect("record negotiated capabilities");
    assert_eq!(
        handle.transport_capabilities_hash(viewer_peer.id()),
        Some(resolution.capabilities_hash())
    );
}

#[test]
fn rejects_invalid_transport_capabilities_without_overwriting_hash() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13550);
    let handle = StreamingHandle::new();
    let valid = sample_resolution();
    handle
        .record_transport_capabilities(&viewer_peer, CapabilityRole::Viewer, valid)
        .expect("record valid capabilities");

    for (invalid_transport, expected_reason) in [
        (
            TransportCapabilityResolution {
                use_datagram: true,
                max_segment_datagram_size: 0,
                ..valid
            },
            "datagram transport resolution requires nonzero datagram size",
        ),
        (
            TransportCapabilityResolution {
                use_datagram: false,
                max_segment_datagram_size: 1_200,
                ..valid
            },
            "stream transport resolution must not carry datagram size",
        ),
    ] {
        let err = handle
            .record_transport_capabilities(&viewer_peer, CapabilityRole::Viewer, invalid_transport)
            .expect_err("invalid transport capabilities rejected");
        match err {
            StreamingProcessError::Handshake(HandshakeError::InvalidTransportCapabilities(
                reason,
            )) => {
                assert!(reason.contains(expected_reason));
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert_eq!(handle.transport_capabilities(viewer_peer.id()), Some(valid));
        assert_eq!(
            handle.transport_capabilities_hash(viewer_peer.id()),
            Some(valid.capabilities_hash())
        );
    }
}

#[test]
fn default_capabilities_match_config_default() {
    let handle = StreamingHandle::new();
    assert_eq!(
        handle.capabilities().bits(),
        config_defaults::streaming::FEATURE_BITS,
        "StreamingHandle::new should seed capability mask from defaults",
    );

    let kp = checked_random_ed25519_keypair();
    let material = StreamingKeyMaterial::new(kp).expect("material");
    let handle_with_material = StreamingHandle::with_key_material(material);
    assert_eq!(
        handle_with_material.capabilities().bits(),
        config_defaults::streaming::FEATURE_BITS,
        "StreamingHandle::with_key_material should seed capability mask from defaults",
    );
}

#[test]
fn validate_manifest_detects_hash_mismatch() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13600);
    let handle = StreamingHandle::new();
    let resolution = sample_resolution();
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Viewer,
        resolution,
        CapabilityFlags::from_bits(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
    );

    let mut manifest = sample_manifest();
    handle
        .apply_manifest_transport_capabilities(viewer_peer.id(), &mut manifest)
        .expect("apply hash");
    manifest.transport_capabilities_hash = hash_with(0xFE);

    let err = handle
        .validate_manifest_transport_capabilities(viewer_peer.id(), &manifest)
        .expect_err("mismatch must raise error");
    assert!(matches!(
        err,
        StreamingProcessError::TransportCapabilitiesHashMismatch { .. }
    ));
}

#[test]
fn process_control_frame_rejects_invalid_manifest() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13700);
    let handle = StreamingHandle::new();
    let resolution = sample_resolution();
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Viewer,
        resolution,
        CapabilityFlags::from_bits(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
    );

    let mut manifest = sample_manifest();
    manifest.transport_capabilities_hash = hash_with(0xEE);
    let frame = ControlFrame::ManifestAnnounce(Box::new(ManifestAnnounceFrame { manifest }));
    let err = handle
        .process_control_frame(&viewer_peer, &frame)
        .expect_err("manifest hash mismatch must be reported");
    assert!(matches!(
        err,
        StreamingProcessError::TransportCapabilitiesHashMismatch { .. }
    ));
}

#[test]
fn process_control_frame_accepts_valid_manifest() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13800);
    let handle = StreamingHandle::new();
    let resolution = sample_resolution();
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Viewer,
        resolution,
        CapabilityFlags::from_bits(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
    );

    let mut manifest = sample_manifest();
    handle
        .apply_manifest_transport_capabilities(viewer_peer.id(), &mut manifest)
        .expect("apply hash");
    let frame = ControlFrame::ManifestAnnounce(Box::new(ManifestAnnounceFrame { manifest }));
    handle
        .process_control_frame(&viewer_peer, &frame)
        .expect("valid manifest must be accepted");
}

#[test]
fn feedback_frames_update_handle_parity() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13850);
    let handle = StreamingHandle::new();
    let resolution = sample_resolution();
    handle
        .record_transport_capabilities(&viewer_peer, CapabilityRole::Viewer, resolution)
        .expect("record capabilities");

    let hint = FeedbackHintFrame {
        stream_id: hash_with(0x99),
        loss_ewma_q16: 5_243,
        latency_gradient_q16: 0,
        observed_rtt_ms: 42,
        report_interval_ms: 0,
        parity_chunks: 0,
    };
    let report = ReceiverReport {
        stream_id: hint.stream_id,
        latest_segment: 8,
        layer_mask: 0,
        measured_throughput_kbps: 1_400,
        rtt_ms: 45,
        loss_percent_x100: 700,
        decoder_buffer_ms: 100,
        active_resolution: Resolution::R720p,
        hdr_active: false,
        ecn_ce_count: 0,
        jitter_ms: 5,
        delivered_sequence: 256,
        parity_applied: 1,
        fec_budget: 1,
        sync_diagnostics: None,
    };

    handle
        .process_control_frame(&viewer_peer, &ControlFrame::FeedbackHint(hint))
        .expect("feedback hint accepted");
    handle
        .process_control_frame(&viewer_peer, &ControlFrame::ReceiverReport(report))
        .expect("receiver report accepted");

    assert_eq!(handle.feedback_parity(viewer_peer.id()), Some(2));

    // Refresh negotiated state to mirror a completed capability handshake before stamping manifests.
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Viewer,
        resolution,
        CapabilityFlags::from_bits(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
    );

    let ready = sample_ticket_ready("feedback-parity", 0x11, 0xA0);
    handle
        .apply_ticket_ready(&ready)
        .expect("ticket ready must register before manifest");

    let mut outbound_hint = FeedbackHintFrame {
        stream_id: Hash::default(),
        loss_ewma_q16: 0,
        latency_gradient_q16: 0,
        observed_rtt_ms: 0,
        report_interval_ms: 0,
        parity_chunks: 0,
    };
    let mut manifest = sample_manifest();
    manifest.transport_capabilities_hash = [0; 32];
    handle
        .populate_manifest(viewer_peer.id(), &mut manifest, &mut outbound_hint)
        .expect("populate manifest and hint");
    assert_eq!(
        manifest.transport_capabilities_hash,
        resolution.capabilities_hash()
    );
    assert_eq!(
        outbound_hint.report_interval_ms,
        resolution.fec_feedback_interval_ms
    );
    assert_eq!(outbound_hint.parity_chunks, 2);
}

#[test]
fn apply_ticket_ready_populates_manifest_routes() {
    let handle = StreamingHandle::new();
    let mut manifest = sample_manifest();
    let route = streaming_route_from_privacy(&sample_privacy_route());
    let base_ready = sample_ticket_ready("route-ready", 0x11, 0xA0);
    let ready = ticket_ready_with_route(&base_ready, route.clone(), 0, 16, true);
    let ticket_id = stream_hash_from_crypto(ready.ticket_id());

    handle
        .apply_ticket_ready(&ready)
        .expect("ticket ready must apply");

    handle
        .apply_manifest_ticket_and_routes(&mut manifest)
        .expect("manifest populated");

    assert_eq!(manifest.public_metadata.access_policy_id, Some(ticket_id));
    assert_eq!(manifest.privacy_routes.len(), 1);
    let expected_route_id: [u8; iroha_crypto::Hash::LENGTH] = route.route_id;
    assert_eq!(manifest.privacy_routes[0].route_id, expected_route_id);
}

#[test]
fn apply_manifest_requires_acknowledged_routes() {
    let handle = StreamingHandle::new();
    let mut manifest = sample_manifest();
    let route = streaming_route_from_privacy(&sample_privacy_route());
    let base_ready = sample_ticket_ready("route-ready", 0x11, 0xA1);
    let ready = ticket_ready_with_route(&base_ready, route.clone(), 0, 8, false);

    handle
        .apply_ticket_ready(&ready)
        .expect("ticket ready must apply");

    let err = handle
        .apply_manifest_ticket_and_routes(&mut manifest)
        .expect_err("manifest must require acknowledged routes");
    match err {
        StreamingProcessError::PrivacyRouteUnacknowledged { route_id } => {
            let expected_route_id: [u8; iroha_crypto::Hash::LENGTH] = route.route_id;
            assert_eq!(route_id, expected_route_id);
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn ticket_revoked_removes_registered_state() {
    let handle = StreamingHandle::new();
    let mut manifest = sample_manifest();
    let stream_id = manifest.stream_id;
    let route = streaming_route_from_privacy(&sample_privacy_route());
    let base_ready = sample_ticket_ready("route-ready", 0x11, 0xA2);
    let domain_id = sample_domain_id("route-ready");
    let ready = ticket_ready_with_route(&base_ready, route, 0, 32, true);
    handle.apply_ticket_ready(&ready).expect("ticket ready");

    let revoked = StreamingTicketRevoked::new(
        domain_id,
        *ready.stream_id(),
        *ready.ticket_id(),
        *ready.ticket().nullifier(),
        17,
        [0xCC; 64],
    );
    handle
        .apply_ticket_revoked(&revoked)
        .expect("ticket revoked");

    let err = handle
        .apply_manifest_ticket_and_routes(&mut manifest)
        .expect_err("manifest should fail without ticket");
    match err {
        StreamingProcessError::MissingStreamTicket { stream } => {
            assert_eq!(stream, stream_id);
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn duplicate_ticket_nullifier_is_rejected() {
    let handle = StreamingHandle::new();
    let first_ready = sample_ticket_ready("dup-nullifier", 0x21, 0x31);
    let first_routes: Vec<StreamingPrivacyRoute> = first_ready
        .routes()
        .iter()
        .map(|binding| binding.route.clone())
        .collect();
    handle
        .register_stream_ticket(&first_ready, first_routes)
        .expect("initial ticket registered");

    let conflicting_ready = StreamingTicketReady::new(
        sample_domain_id("dup-nullifier-alt"),
        iroha_crypto::Hash::prehashed(hash_with(0x22)),
        first_ready.ticket().clone(),
        first_ready.routes().clone(),
    );
    let conflict_routes: Vec<StreamingPrivacyRoute> = conflicting_ready
        .routes()
        .iter()
        .map(|binding| binding.route.clone())
        .collect();
    let err = handle
        .register_stream_ticket(&conflicting_ready, conflict_routes)
        .expect_err("duplicate nullifier should be rejected");
    assert!(
        matches!(err, StreamingProcessError::DuplicateTicketNullifier { .. }),
        "unexpected error: {err:?}"
    );
}

#[test]
fn ticket_envelope_commitment_mismatch_is_rejected() {
    let handle = StreamingHandle::new();
    let base_ready = sample_ticket_ready("ticket-envelope-mismatch", 0x31, 0x41);

    let mut streaming_route = streaming_route_from_privacy(&sample_privacy_route());
    let body = TicketBodyV1 {
        blinded_cid: [0xAA; 32],
        scope: TicketScopeV1::Read,
        max_uses: 1,
        valid_after: 1_701_000_000,
        valid_until: 1_701_000_600,
        issuer_id: base_ready.ticket().owner().clone(),
        salt_epoch: 7,
        policy_flags: 0,
        metadata: Metadata::default(),
    };
    let mut commitment = body.compute_commitment();
    commitment[0] ^= 0xFF;
    let envelope = TicketEnvelopeV1 {
        body,
        commitment,
        zk_proof: Vec::new(),
        signature: iroha_crypto::Signature::from_hex("00").expect("signature"),
        nullifier: [0xBB; 32],
    };
    streaming_route = streaming_route.with_ticket(envelope);

    let ready = ticket_ready_with_route(&base_ready, streaming_route.clone(), 0, 16, true);

    let err = handle
        .apply_ticket_ready(&ready)
        .expect_err("mismatched ticket commitment should be rejected");
    match err {
        StreamingProcessError::TicketEnvelopeInvalid { route_id, .. } => {
            let expected: [u8; iroha_crypto::Hash::LENGTH] = streaming_route.route_id;
            assert_eq!(route_id, expected);
        }
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn manifest_publisher_sends_manifest_and_hint() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13900);
    let handle = StreamingHandle::new();
    let resolution = sample_resolution();
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Publisher,
        resolution,
        CapabilityFlags::from_bits(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
    );
    let ready = sample_ticket_ready("manifest-publisher", 0x11, 0xA0);
    handle
        .apply_ticket_ready(&ready)
        .expect("ticket ready must register before announce");

    let hint = FeedbackHintFrame {
        stream_id: hash_with(0x55),
        loss_ewma_q16: 5_243,
        latency_gradient_q16: 0,
        observed_rtt_ms: 40,
        report_interval_ms: 0,
        parity_chunks: 0,
    };
    let report = ReceiverReport {
        stream_id: hint.stream_id,
        latest_segment: 9,
        layer_mask: 0,
        measured_throughput_kbps: 1_500,
        rtt_ms: 44,
        loss_percent_x100: 700,
        decoder_buffer_ms: 120,
        active_resolution: Resolution::R1080p,
        hdr_active: false,
        ecn_ce_count: 0,
        jitter_ms: 4,
        delivered_sequence: 300,
        parity_applied: 1,
        fec_budget: 2,
        sync_diagnostics: None,
    };

    handle
        .process_control_frame(&viewer_peer, &ControlFrame::FeedbackHint(hint))
        .expect("feedback hint accepted");
    handle
        .process_control_frame(&viewer_peer, &ControlFrame::ReceiverReport(report))
        .expect("receiver report accepted");

    let tx = TestControlTx::default();
    let publisher = ManifestPublisher::new(handle.clone(), tx.clone());

    let manifest = sample_manifest();
    let transport_hash = resolution.capabilities_hash();

    publisher
        .announce(&viewer_peer, manifest, None)
        .expect("manifest announce");

    let frames = tx.frames();
    assert_eq!(frames.len(), 2, "manifest and feedback hint expected");
    assert_eq!(frames[0].0, viewer_peer.id().clone());
    match &frames[0].1 {
        ControlFrame::ManifestAnnounce(frame) => {
            assert_eq!(frame.manifest.transport_capabilities_hash, transport_hash);
            assert_eq!(frame.manifest.stream_id, hash_with(0x11));
        }
        other => panic!("unexpected frame: {other:?}"),
    }
    match &frames[1].1 {
        ControlFrame::FeedbackHint(out_hint) => {
            assert_eq!(out_hint.stream_id, hash_with(0x11));
            assert_eq!(out_hint.parity_chunks, 2);
            assert_eq!(
                out_hint.report_interval_ms,
                resolution.fec_feedback_interval_ms
            );
        }
        other => panic!("unexpected frame: {other:?}"),
    }
}

#[test]
fn manifest_publisher_emits_manifest_without_feedback_when_missing_state() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13950);
    let handle = StreamingHandle::new();
    let resolution = sample_resolution();
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Publisher,
        resolution,
        CapabilityFlags::from_bits(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
    );
    let ready = sample_ticket_ready("manifest-publisher-no-feedback", 0x11, 0xA0);
    handle
        .apply_ticket_ready(&ready)
        .expect("ticket ready must register before announce");

    let tx = TestControlTx::default();
    let publisher = ManifestPublisher::new(handle.clone(), tx.clone());

    let manifest = sample_manifest();
    let transport_hash = resolution.capabilities_hash();

    publisher
        .announce(&viewer_peer, manifest, None)
        .expect("manifest announce without feedback");

    let frames = tx.frames();
    assert_eq!(frames.len(), 1, "only manifest expected without feedback");
    match &frames[0].1 {
        ControlFrame::ManifestAnnounce(frame) => {
            assert_eq!(frame.manifest.transport_capabilities_hash, transport_hash);
        }
        other => panic!("unexpected frame: {other:?}"),
    }
}

#[test]
fn manifest_requires_privacy_route_ack_before_delivery() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13960);
    let handle = StreamingHandle::new();
    let tx = TestControlTx::default();
    let publisher = ManifestPublisher::new(handle.clone(), tx.clone());

    let resolution = sample_resolution();
    let negotiated = CapabilityFlags::from_bits(CapabilityFlags::FEATURE_ENTROPY_BUNDLED | 0b101);
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Publisher,
        resolution,
        negotiated,
    );

    let stream_id = hash_with(0x91);
    let route = privacy_route_with_seed(0xA1, 24);
    let streaming_route = streaming_route_from_privacy(&route);
    let base_ready = sample_ticket_ready("nsc", 0x91, 0x92);
    let ready = ticket_ready_with_route(
        &base_ready,
        streaming_route.clone(),
        0,
        route.expiry_segment,
        false,
    );
    let ticket_id = stream_hash_from_crypto(ready.ticket_id());
    let routes = vec![streaming_route];
    handle
        .register_stream_ticket(&ready, routes)
        .expect("register stream ticket");

    let mut manifest = sample_manifest();
    manifest.stream_id = stream_id;
    manifest.segment_number = 8;
    manifest.content_key_id = 77;
    manifest.public_metadata.access_policy_id = None;
    manifest.privacy_routes.clear();

    let updates = handle
        .prepare_privacy_route_updates(
            &stream_id,
            manifest.content_key_id,
            manifest.segment_number,
            manifest.segment_number + 3,
        )
        .expect("prepare privacy route updates");
    assert_eq!(updates.len(), 1, "single route provision expected");
    let prepared = &updates[0];
    assert_eq!(prepared.update.route_id, route.route_id);
    assert_eq!(prepared.update.stream_id, stream_id);
    assert_eq!(prepared.update.content_key_id, manifest.content_key_id);
    assert_eq!(prepared.update.valid_from_segment, manifest.segment_number);
    assert_eq!(
        prepared.update.valid_until_segment,
        route.expiry_segment.min(manifest.segment_number + 3)
    );
    assert_eq!(prepared.update.exit_token, route.ticket_exit);
    assert_eq!(prepared.exit_relay, route.exit);

    let err = publisher
        .announce(&viewer_peer, manifest.clone(), None)
        .expect_err("manifest must be gated until privacy route is acknowledged");
    assert!(matches!(
        err,
        StreamingProcessError::PrivacyRouteUnacknowledged { route_id } if route_id == route.route_id
    ));
    assert!(
        tx.frames().is_empty(),
        "no frames should be sent before the privacy route is acknowledged"
    );

    handle
        .record_privacy_route_ack(&route.route_id)
        .expect("record privacy route acknowledgement");

    publisher
        .announce(&viewer_peer, manifest.clone(), None)
        .expect("manifest should be delivered once the route is acknowledged");

    let frames = tx.frames();
    assert!(
        !frames.is_empty(),
        "expected manifest frames once privacy route is acknowledged"
    );

    let manifest_frame = frames
        .iter()
        .find_map(|(_, frame)| match frame {
            ControlFrame::ManifestAnnounce(frame) => Some(&frame.manifest),
            _ => None,
        })
        .expect("manifest announce frame present");

    assert_eq!(
        manifest_frame.privacy_routes,
        vec![route.clone()],
        "acknowledged routes should populate the manifest"
    );
    assert_eq!(
        manifest_frame.public_metadata.access_policy_id,
        Some(ticket_id),
        "manifest should advertise the ticket id as access policy"
    );
}

#[test]
fn manifest_publisher_triggers_privacy_route_provisioning() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13961);
    let mut handle = StreamingHandle::new();
    let recorder = RecordingSoranetTransport::default();
    handle.set_soranet_transport(Some(Arc::new(recorder.clone())));

    let route = soranet_privacy_route(0xB6, 24);
    let streaming_route = streaming_route_from_privacy(&route);
    let base_ready = sample_ticket_ready("nsc", 0x19, 0x29);
    let ready = ticket_ready_with_route(
        &base_ready,
        streaming_route.clone(),
        0,
        route.expiry_segment,
        false,
    );
    handle
        .register_stream_ticket(&ready, vec![streaming_route])
        .expect("register stream ticket");

    let mut manifest = sample_manifest();
    manifest.stream_id = stream_hash_from_crypto(ready.stream_id());
    manifest.segment_number = 8;
    manifest.content_key_id = 64;
    manifest.public_metadata.access_policy_id = None;
    manifest.privacy_routes.clear();

    let tx = TestControlTx::default();
    let publisher = ManifestPublisher::new(handle, tx);
    let err = publisher
        .announce(&viewer_peer, manifest, None)
        .expect_err("manifest must be gated until privacy route is acknowledged");
    assert!(matches!(
        err,
        StreamingProcessError::PrivacyRouteUnacknowledged { route_id } if route_id == route.route_id
    ));
    assert!(
        recorder.wait_for_calls(1, Duration::from_millis(250)),
        "auto-provisioning should call the SoraNet transport"
    );
}

#[test]
fn manifest_publisher_skips_provisioning_when_disabled() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13962);
    let mut handle = StreamingHandle::new();
    let mut config = actual::StreamingSoranet::from_defaults();
    config.enabled = false;
    handle.set_soranet_config(&config);
    let recorder = RecordingSoranetTransport::default();
    handle.set_soranet_transport(Some(Arc::new(recorder.clone())));

    let resolution = sample_resolution();
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Publisher,
        resolution,
        CapabilityFlags::from_bits(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
    );

    let ready = sample_ticket_ready("nsc", 0x1A, 0x2A);
    handle
        .apply_ticket_ready(&ready)
        .expect("ticket ready must register before announce");

    let mut manifest = sample_manifest();
    manifest.stream_id = stream_hash_from_crypto(ready.stream_id());
    manifest.segment_number = 8;
    manifest.content_key_id = 64;
    manifest.public_metadata.access_policy_id = None;
    manifest.privacy_routes.clear();

    let tx = TestControlTx::default();
    let publisher = ManifestPublisher::new(handle, tx);
    publisher
        .announce(&viewer_peer, manifest, None)
        .expect("manifest announce when provisioning disabled");

    assert!(
        recorder.calls().is_empty(),
        "provisioning should be skipped when disabled"
    );
}

#[test]
fn prepare_privacy_route_updates_for_manifest_uses_window_segments() {
    let mut handle = StreamingHandle::new();
    let mut config = actual::StreamingSoranet::from_defaults();
    config.provision_window_segments = 4;
    handle.set_soranet_config(&config);

    let route = soranet_privacy_route(0xB7, 24);
    let streaming_route = streaming_route_from_privacy(&route);
    let base_ready = sample_ticket_ready("nsc", 0x21, 0x31);
    let ready = ticket_ready_with_route(
        &base_ready,
        streaming_route.clone(),
        0,
        route.expiry_segment,
        false,
    );
    handle
        .register_stream_ticket(&ready, vec![streaming_route])
        .expect("register stream ticket");

    let mut manifest = sample_manifest();
    manifest.stream_id = stream_hash_from_crypto(ready.stream_id());
    manifest.segment_number = 9;
    manifest.content_key_id = 64;
    manifest.public_metadata.access_policy_id = None;
    manifest.privacy_routes.clear();

    let updates = handle
        .prepare_privacy_route_updates_for_manifest(&manifest)
        .expect("prepare manifest privacy route updates");
    assert_eq!(updates.len(), 1);
    let prepared = &updates[0];
    assert_eq!(prepared.update.valid_from_segment, 9);
    assert_eq!(prepared.update.valid_until_segment, 11);
}

#[test]
fn prepare_privacy_route_updates_does_not_call_transport() {
    let mut handle = StreamingHandle::new();
    let recorder = RecordingSoranetTransport::default();
    handle.set_soranet_transport(Some(Arc::new(recorder.clone())));

    let route = soranet_privacy_route(0xB5, 24);
    let streaming_route = streaming_route_from_privacy(&route);
    let base_ready = sample_ticket_ready("nsc", 0x31, 0x32);
    let ready = ticket_ready_with_route(
        &base_ready,
        streaming_route.clone(),
        0,
        route.expiry_segment,
        false,
    );
    handle
        .register_stream_ticket(&ready, vec![streaming_route])
        .expect("register stream ticket");

    let stream_id = stream_hash_from_crypto(ready.stream_id());
    let updates = handle
        .prepare_privacy_route_updates(&stream_id, 77, 0, 8)
        .expect("prepare privacy route updates");
    assert_eq!(updates.len(), 1, "single route provision expected");
    assert!(
        updates[0].update.soranet.is_some(),
        "soranet metadata must be surfaced in prepared update"
    );

    assert!(
        recorder.calls().is_empty(),
        "prepare_privacy_route_updates should not invoke transport I/O"
    );
}

#[test]
fn filesystem_soranet_provisioner_writes_updates_to_disk() {
    let (dir, exit, update) = filesystem_route_fixture();
    let provisioner = FilesystemSoranetProvisioner::new(dir.path().to_path_buf(), 0);

    provisioner
        .provision_privacy_route(&update, &exit)
        .expect("provision privacy route");

    let exit_dir = dir
        .path()
        .join(format!("exit-{}", hex::encode(exit.relay_id)))
        .join(NORITO_STREAM_SUBDIR);
    assert!(
        exit_dir.is_dir(),
        "provisioner should create exit-specific directory"
    );
    let mut entries = fs::read_dir(&exit_dir)
        .expect("read spool directory")
        .map(|res| res.expect("dir entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "norito"))
        .collect::<Vec<_>>();
    entries.sort();
    assert_eq!(
        entries.len(),
        1,
        "exactly one queued privacy route update expected"
    );

    let encoded = fs::read(&entries[0]).expect("read spooled file");
    let decoded: PrivacyRouteUpdate =
        decode_from_bytes(&encoded).expect("decode privacy route update");
    assert_eq!(decoded, update);
}

#[test]
fn filesystem_soranet_provisioner_rejects_when_budget_exceeded() {
    let (dir, exit, update) = filesystem_route_fixture();
    #[cfg(feature = "telemetry")]
    let metrics = Arc::new(crate::telemetry::Metrics::default());
    #[cfg(feature = "telemetry")]
    let telemetry = crate::telemetry::StreamingTelemetry::new(metrics.clone(), true);
    let provisioner = {
        let base = FilesystemSoranetProvisioner::new(dir.path().to_path_buf(), 1);
        #[cfg(feature = "telemetry")]
        let base = base.with_telemetry(telemetry);
        base
    };

    let err = provisioner
        .provision_privacy_route(&update, &exit)
        .expect_err("spool budget should reject updates");
    assert!(err.to_string().contains("spool budget"));
    #[cfg(feature = "telemetry")]
    {
        assert_eq!(
            metrics
                .storage_budget_exceeded_total
                .with_label_values(&["soranet_spool"])
                .get(),
            1
        );
        assert_eq!(
            metrics
                .storage_budget_bytes_limit
                .with_label_values(&["soranet_spool"])
                .get(),
            1
        );
    }
}

#[test]
fn filesystem_soranet_provisioner_routes_kaigi_updates() {
    let dir = tempdir().expect("create temp dir");
    let provisioner = FilesystemSoranetProvisioner::new(dir.path().to_path_buf(), 0);
    let exit = PrivacyRelay {
        relay_id: hash_with(0xE9),
        endpoint: Multiaddr::from("/dns/exit-kaigi/udp/9443/quic"),
        key_fingerprint: hash_with(0xEA),
        capabilities: PrivacyCapabilities::from_bits(0b110),
    };
    let update = PrivacyRouteUpdate {
        route_id: hash_with(0xB1),
        stream_id: hash_with(0xB3),
        content_key_id: 24,
        valid_from_segment: 8,
        valid_until_segment: 11,
        exit_token: vec![0xCA, 0xFE, 0xBA, 0xBE],
        soranet: Some(SoranetRoute {
            channel_id: SoranetChannelId::new(hash_with(0xC7)),
            exit_multiaddr: Multiaddr::from("/dns/kaigi-hub/tcp/9922/ws"),
            padding_budget_ms: Some(15),
            access_kind: SoranetAccessKind::Authenticated,
            stream_tag: SoranetStreamTag::Kaigi,
        }),
    };

    provisioner
        .provision_privacy_route(&update, &exit)
        .expect("provision kaigi route");

    let exit_dir = dir
        .path()
        .join(format!("exit-{}", hex::encode(exit.relay_id)))
        .join(KAIGI_STREAM_SUBDIR);
    assert!(
        exit_dir.is_dir(),
        "provisioner should create kaigi-specific directory"
    );
    let entries = fs::read_dir(&exit_dir)
        .expect("read kaigi spool directory")
        .map(|res| res.expect("dir entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "norito"))
        .collect::<Vec<_>>();
    assert_eq!(entries.len(), 1);
}

#[test]
fn prepare_privacy_route_updates_uses_soranet_defaults() {
    let mut handle = StreamingHandle::new();
    let recorder = RecordingSoranetTransport::default();
    handle.set_soranet_transport(Some(Arc::new(recorder.clone())));
    let config = actual::StreamingSoranet::from_defaults();
    handle.set_soranet_config(&config);

    let streaming_route = streaming_route_from_privacy(&sample_privacy_route());
    let base_ready = sample_ticket_ready("nsc", 0x52, 0x62);
    let ready = ticket_ready_with_route(
        &base_ready,
        streaming_route.clone(),
        0,
        streaming_route.expiry_segment,
        false,
    );
    handle
        .register_stream_ticket(&ready, vec![streaming_route])
        .expect("register stream ticket");

    let stream_id = stream_hash_from_crypto(ready.stream_id());
    let updates = handle
        .prepare_privacy_route_updates(&stream_id, 91, 0, 12)
        .expect("prepare privacy route updates");

    assert!(
        updates.iter().all(|update| update.update.soranet.is_some()),
        "expected prepared updates to include SoraNet metadata derived from defaults"
    );
    assert!(
        recorder.calls().is_empty(),
        "prepare_privacy_route_updates should not invoke SoraNet transport"
    );
}

#[test]
fn soranet_provision_queue_reports_backpressure() {
    let mut handle = StreamingHandle::new();
    let mut config = actual::StreamingSoranet::from_defaults();
    config.provision_queue_capacity = 1;
    handle.set_soranet_config(&config);

    let (transport, release_tx) = BlockingSoranetTransport::new();
    handle.set_soranet_transport(Some(Arc::new(transport)));

    let routes = [
        soranet_privacy_route(0xC7, 18),
        soranet_privacy_route(0xC8, 18),
        soranet_privacy_route(0xC9, 18),
    ];
    let bindings = routes
        .iter()
        .map(|route| {
            let streaming_route = streaming_route_from_privacy(route);
            StreamingRouteBinding::new(streaming_route, 0, route.expiry_segment, false)
        })
        .collect::<Vec<_>>();
    let base_ready = sample_ticket_ready("nsc", 0x41, 0x51);
    let ready = StreamingTicketReady::new(
        base_ready.domain().clone(),
        *base_ready.stream_id(),
        base_ready.ticket().clone(),
        bindings,
    );
    let streaming_routes = routes.iter().map(streaming_route_from_privacy).collect();
    handle
        .register_stream_ticket(&ready, streaming_routes)
        .expect("register stream ticket");

    let stream_id = stream_hash_from_crypto(ready.stream_id());
    let err = handle
        .queue_privacy_route_updates(&stream_id, 61, 0, 5)
        .expect_err("queue capacity should trigger backpressure");
    match err {
        StreamingProcessError::SoranetProvision { source, .. } => {
            assert_eq!(source.to_string(), "soranet provision queue full");
        }
        other => panic!("unexpected error: {other:?}"),
    }

    for _ in 0..3 {
        let _ = release_tx.send(());
    }
}

#[test]
fn provision_state_update_ignores_missing_ticket() {
    let handle = StreamingHandle::new();
    let route = sample_privacy_route();
    let streaming_route = streaming_route_from_privacy(&route);
    let ready = sample_ticket_ready("nsc", 0x52, 0x62);
    handle
        .register_stream_ticket(&ready, vec![streaming_route])
        .expect("register stream ticket");
    let stream_id = stream_hash_from_crypto(ready.stream_id());
    handle
        .unregister_stream_ticket(&stream_id)
        .expect("unregister stream ticket");

    let result = mark_privacy_route_provisioned_in_state(
        handle.inner.as_ref(),
        &stream_id,
        &route.route_id,
        1,
    );
    assert!(
        handle_provisioned_state_update(result, stream_id, route.route_id).is_ok(),
        "missing tickets should be ignored after provisioning races"
    );
}

#[test]
fn set_soranet_config_populates_missing_metadata() {
    let mut config = actual::StreamingSoranet::from_defaults();
    config.exit_multiaddr = "/dns/exit-default.test/quic".to_owned();
    config.padding_budget_ms = Some(37);
    config.access_kind = actual::StreamingSoranetAccessKind::ReadOnly;
    config.channel_salt = "override-domain".to_owned();

    let mut handle = StreamingHandle::new();
    handle.set_soranet_config(&config);

    let ready = sample_ticket_ready("apply-soranet", 0x51, 0x61);
    let routes = ready
        .routes()
        .iter()
        .map(|binding| binding.route.clone())
        .collect();
    handle
        .register_stream_ticket(&ready, routes)
        .expect("register stream ticket with defaults");

    let stream_id = stream_hash_from_crypto(ready.stream_id());
    let tickets = handle
        .inner
        .stream_tickets
        .read()
        .expect("ticket state lock");
    let state = tickets.get(&stream_id).expect("ticket registered");
    let route_state = state.routes.values().next().expect("route entry present");
    let soranet = route_state
        .route
        .soranet()
        .expect("soranet defaults must be attached");

    assert_eq!(soranet.exit_multiaddr, config.exit_multiaddr);
    assert_eq!(soranet.padding_budget_ms(), config.padding_budget_ms);
    assert_eq!(soranet.access_kind, StreamingSoranetAccessKind::ReadOnly);

    let expected_channel: [u8; 32] = {
        let mut hasher = Blake3Hasher::new();
        hasher.update(config.channel_salt.as_bytes());
        hasher.update(&stream_id);
        hasher.update(&route_state.route.route_id);
        hasher.finalize().into()
    };
    assert_eq!(soranet.channel_id, expected_channel);
}

#[test]
fn set_soranet_config_disabled_skips_population() {
    let mut config = actual::StreamingSoranet::from_defaults();
    config.enabled = false;

    let mut handle = StreamingHandle::new();
    handle.set_soranet_config(&config);

    let ready = sample_ticket_ready("apply-soranet-disabled", 0x71, 0x81);
    let routes = ready
        .routes()
        .iter()
        .map(|binding| binding.route.clone())
        .collect();
    handle
        .register_stream_ticket(&ready, routes)
        .expect("register stream ticket without defaults");

    let stream_id = stream_hash_from_crypto(ready.stream_id());
    let tickets = handle
        .inner
        .stream_tickets
        .read()
        .expect("ticket state lock");
    let state = tickets.get(&stream_id).expect("ticket registered");
    let route_state = state.routes.values().next().expect("route entry present");
    assert!(
        route_state.route.soranet().is_none(),
        "soranet metadata should not attach when disabled"
    );
}

#[test]
fn privacy_route_expiry_blocks_updates_and_manifest() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13961);
    let handle = StreamingHandle::new();
    let tx = TestControlTx::default();
    let publisher = ManifestPublisher::new(handle.clone(), tx);

    let resolution = sample_resolution();
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Publisher,
        resolution,
        CapabilityFlags::from_bits(0b11),
    );

    let stream_id = hash_with(0xA3);
    let route = privacy_route_with_seed(0xB1, 5);
    let streaming_route = streaming_route_from_privacy(&route);
    let base_ready = sample_ticket_ready("nsc", 0xA3, 0xA4);
    let ready = ticket_ready_with_route(
        &base_ready,
        streaming_route.clone(),
        0,
        route.expiry_segment,
        false,
    );
    handle
        .register_stream_ticket(&ready, vec![streaming_route])
        .expect("register stream ticket");

    let mut manifest = sample_manifest();
    manifest.stream_id = stream_id;
    manifest.segment_number = 4;
    manifest.content_key_id = 33;
    manifest.public_metadata.access_policy_id = None;
    manifest.privacy_routes.clear();

    let initial_updates = handle
        .prepare_privacy_route_updates(&stream_id, 33, 3, 5)
        .expect("prepare updates within validity window");
    assert_eq!(initial_updates.len(), 1, "expected one initial update");
    handle
        .record_privacy_route_ack(&route.route_id)
        .expect("ack initial route provisioning");

    let expired_err = handle
        .prepare_privacy_route_updates(&stream_id, 33, 6, 7)
        .expect_err("updates beyond expiry must fail");
    assert!(matches!(
        expired_err,
        StreamingProcessError::PrivacyRouteExpired {
            route_id,
            expiry_segment,
            requested_segment
        } if route_id == route.route_id && expiry_segment == 5 && requested_segment == 6
    ));

    manifest.segment_number = 6;
    let announce_err = publisher
        .announce(&viewer_peer, manifest, None)
        .expect_err("manifest past expiry must be rejected");
    assert!(matches!(
    announce_err,
    StreamingProcessError::NoActivePrivacyRoutes { stream, segment }
        if stream == stream_id && segment == 6
    ));
}

#[test]
fn sync_policy_detects_hard_cap() {
    let policy = SyncPolicy {
        enabled: true,
        observe_only: false,
        min_window_ms: 100,
        ewma_threshold_ms: 10,
        hard_cap_ms: 12,
    };
    let diagnostics = SyncDiagnostics {
        window_ms: 250,
        samples: 96,
        avg_audio_jitter_ms: 4,
        max_audio_jitter_ms: 7,
        avg_av_drift_ms: 3,
        max_av_drift_ms: 15,
        ewma_av_drift_ms: 4,
        violation_count: 1,
    };
    assert!(matches!(
        policy.violation(&diagnostics),
        Some(SyncViolation::HardCap {
            observed_ms: 15,
            hard_cap_ms: 12,
            window_ms: 250
        })
    ));
}

#[test]
fn receiver_report_violation_returns_error() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13855);
    let handle = StreamingHandle::new().with_sync_policy(SyncPolicy {
        enabled: true,
        observe_only: false,
        min_window_ms: 100,
        ewma_threshold_ms: 8,
        hard_cap_ms: 14,
    });
    let resolution = sample_resolution();
    handle
        .record_transport_capabilities(&viewer_peer, CapabilityRole::Viewer, resolution)
        .expect("record capabilities");

    let report = ReceiverReport {
        stream_id: hash_with(0xAB),
        latest_segment: 16,
        layer_mask: 0,
        measured_throughput_kbps: 1_800,
        rtt_ms: 40,
        loss_percent_x100: 500,
        decoder_buffer_ms: 120,
        active_resolution: Resolution::R720p,
        hdr_active: false,
        ecn_ce_count: 0,
        jitter_ms: 4,
        delivered_sequence: 512,
        parity_applied: 0,
        fec_budget: 0,
        sync_diagnostics: Some(SyncDiagnostics {
            window_ms: 200,
            samples: 128,
            avg_audio_jitter_ms: 5,
            max_audio_jitter_ms: 9,
            avg_av_drift_ms: -6,
            max_av_drift_ms: 10,
            ewma_av_drift_ms: 12,
            violation_count: 4,
        }),
    };

    let err = handle
        .process_control_frame(&viewer_peer, &ControlFrame::ReceiverReport(report))
        .expect_err("violation must be surfaced");
    assert!(matches!(
        err,
        StreamingProcessError::AudioSyncViolation { .. }
    ));
}

#[test]
#[allow(clippy::too_many_lines)]
fn privacy_route_reprovision_required_for_extended_window() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13962);
    let handle = StreamingHandle::new();

    let resolution = sample_resolution();
    let negotiated = CapabilityFlags::from_bits(CapabilityFlags::FEATURE_ENTROPY_BUNDLED | 0b101);
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Publisher,
        resolution,
        negotiated,
    );

    let stream_id = hash_with(0xC1);
    let route = privacy_route_with_seed(0xD1, 40);
    let streaming_route = streaming_route_from_privacy(&route);
    let base_ready = sample_ticket_ready("nsc", 0xC1, 0xC2);
    let ready = ticket_ready_with_route(
        &base_ready,
        streaming_route.clone(),
        0,
        route.expiry_segment,
        false,
    );
    let ticket_id = stream_hash_from_crypto(ready.ticket_id());
    handle
        .register_stream_ticket(&ready, vec![streaming_route])
        .expect("register stream ticket");

    let mut manifest = sample_manifest();
    manifest.stream_id = stream_id;
    manifest.segment_number = 8;
    manifest.content_key_id = 55;
    manifest.public_metadata.access_policy_id = None;
    manifest.privacy_routes.clear();

    // First provisioning window covers the initial segment range.
    let initial_updates = handle
        .prepare_privacy_route_updates(&stream_id, manifest.content_key_id, 8, 12)
        .expect("prepare initial route updates");
    assert_eq!(initial_updates.len(), 1);
    let prepared = &initial_updates[0];
    assert_eq!(prepared.update.route_id, route.route_id);
    assert_eq!(prepared.update.valid_from_segment, 8);
    assert_eq!(prepared.update.valid_until_segment, 12);

    handle
        .record_privacy_route_ack(&route.route_id)
        .expect("acknowledge initial provisioning");

    let tx_initial = TestControlTx::default();
    let publisher_initial = ManifestPublisher::new(handle.clone(), tx_initial.clone());
    publisher_initial
        .announce(&viewer_peer, manifest.clone(), None)
        .expect("manifest delivered after initial ack");
    assert!(
        tx_initial
            .frames()
            .iter()
            .any(|(_, frame)| matches!(frame, ControlFrame::ManifestAnnounce(_))),
        "initial manifest announce expected after ack"
    );

    // Extend the validity window; reprovisioning should be required.
    let next_segment = 13;
    let extended_updates = handle
        .prepare_privacy_route_updates(&stream_id, manifest.content_key_id, next_segment, 18)
        .expect("prepare extended route updates");
    assert_eq!(extended_updates.len(), 1);
    let reprovisioned = &extended_updates[0];
    assert_eq!(reprovisioned.update.valid_from_segment, next_segment);
    assert_eq!(reprovisioned.update.valid_until_segment, 18);

    let mut next_manifest = manifest.clone();
    next_manifest.segment_number = next_segment;
    next_manifest.public_metadata.access_policy_id = None;
    next_manifest.privacy_routes.clear();

    let tx_next = TestControlTx::default();
    let publisher_next = ManifestPublisher::new(handle.clone(), tx_next.clone());
    let reprovision_err = publisher_next
        .announce(&viewer_peer, next_manifest.clone(), None)
        .expect_err("manifest must be gated until reprovisioned route is acknowledged");
    assert!(matches!(
        reprovision_err,
        StreamingProcessError::PrivacyRouteUnacknowledged { route_id } if route_id == route.route_id
    ));
    assert!(
        tx_next.frames().is_empty(),
        "no frames should be sent before extended window is acknowledged"
    );

    handle
        .record_privacy_route_ack(&route.route_id)
        .expect("acknowledge extended provisioning");

    publisher_next
        .announce(&viewer_peer, next_manifest.clone(), None)
        .expect("manifest delivered after extended ack");

    let frames = tx_next.frames();
    let manifest_frame = frames
        .iter()
        .find_map(|(_, frame)| match frame {
            ControlFrame::ManifestAnnounce(frame) => Some(&frame.manifest),
            _ => None,
        })
        .expect("manifest announce frame present after extended ack");

    assert_eq!(
        manifest_frame.segment_number, next_segment,
        "manifest should target the extended segment"
    );
    assert_eq!(
        manifest_frame.privacy_routes,
        vec![route.clone()],
        "acknowledged route should populate manifest after reprovision"
    );
    assert_eq!(
        manifest_frame.public_metadata.access_policy_id,
        Some(ticket_id),
        "manifest should advertise ticket id once reprovisioned route is acknowledged"
    );
}

#[test]
fn apply_manifest_capabilities_reflect_configured_features() {
    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13990);
    let capabilities = CapabilityFlags::from_bits(0b101);
    let handle = StreamingHandle::new().with_capabilities(capabilities);
    let resolution = sample_resolution();
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Publisher,
        resolution,
        CapabilityFlags::from_bits(
            CapabilityFlags::FEATURE_ENTROPY_BUNDLED | CapabilityFlags::FEATURE_FEEDBACK_HINTS,
        ),
    );

    let mut manifest = sample_manifest();
    // overwrite capability field to ensure method updates it
    manifest.capabilities = CapabilityFlags::from_bits(0);

    handle
        .apply_manifest_transport_capabilities(viewer_peer.id(), &mut manifest)
        .expect("apply transport hash");

    assert_eq!(manifest.capabilities, handle.capabilities());
}

#[test]
fn bundled_manifest_capabilities_include_entropy_and_accel_bits() {
    let bundled_bits = CapabilityFlags::from_bits(
        CapabilityFlags::FEATURE_ENTROPY_BUNDLED | CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD,
    );
    let mut handle = StreamingHandle::new().with_capabilities(bundled_bits);
    handle.entropy_mode = EntropyMode::RansBundled;
    handle.bundle_accel = actual::BundleAcceleration::CpuSimd;

    let viewer_keys = checked_random_keypair();
    let viewer_peer = make_peer(&viewer_keys, 13991);
    let resolution = sample_resolution();
    record_peer_capabilities(
        &handle,
        &viewer_peer,
        CapabilityRole::Publisher,
        resolution,
        CapabilityFlags::from_bits(
            CapabilityFlags::FEATURE_ENTROPY_BUNDLED
                | CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD,
        ),
    );

    let mut manifest = sample_manifest();
    manifest.capabilities = CapabilityFlags::from_bits(0);

    handle
        .apply_manifest_transport_capabilities(viewer_peer.id(), &mut manifest)
        .expect("apply transport hash");

    assert!(
        manifest
            .capabilities
            .contains(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
        "manifest should advertise bundled entropy capability"
    );
    assert!(
        manifest
            .capabilities
            .contains(CapabilityFlags::FEATURE_BUNDLE_ACCEL_CPU_SIMD),
        "manifest should advertise configured acceleration capability"
    );
}

#[cfg(feature = "quic")]
async fn run_publisher_transport_negotiation(
    server: iroha_p2p::streaming::StreamingServer,
    publisher_handle: StreamingHandle,
    viewer_peer: Peer,
) {
    use norito::streaming::TransportCapabilities;
    use tokio::time::{Duration as TokioDuration, sleep};
    let mut conn = server.accept().await.expect("accept");
    let mut publisher_caps = TransportCapabilities::kyber768_default();
    publisher_caps.max_segment_datagram_size = 1_100;
    let (ack, resolution) = publisher_handle
        .negotiate_publisher_transport(&viewer_peer, &mut conn, publisher_caps)
        .await
        .expect("publisher negotiation");
    assert_eq!(ack.max_datagram_size, resolution.max_segment_datagram_size);
    assert_eq!(
        publisher_handle.transport_capabilities_hash(viewer_peer.id()),
        Some(resolution.capabilities_hash())
    );
    sleep(TokioDuration::from_millis(50)).await;
    conn.close();
}

#[cfg(feature = "quic")]
async fn run_viewer_transport_negotiation(
    settings: iroha_p2p::streaming::quic::TransportConfigSettings,
    listen_port: u16,
    server_certificate_fingerprint: iroha_p2p::streaming::quic::CertificateFingerprint,
    viewer_handle: StreamingHandle,
    publisher_peer: Peer,
) {
    use iroha_p2p::streaming::StreamingClient;
    use norito::streaming::{AudioCapability, CapabilityFlags, Resolution, TransportCapabilities};

    let mut client = StreamingClient::connect(
        &format!("/ip4/127.0.0.1/udp/{listen_port}/quic"),
        server_certificate_fingerprint,
        settings,
    )
    .await
    .expect("client");

    let mut viewer_caps = TransportCapabilities::kyber768_default();
    viewer_caps.max_segment_datagram_size = 1_000;
    let report = CapabilityReport {
        stream_id: hash_with(0x99),
        endpoint_role: CapabilityRole::Viewer,
        protocol_version: 1,
        max_resolution: Resolution::R1080p,
        hdr_supported: true,
        capture_hdr: false,
        neural_bundles: vec!["bundle".into()],
        audio_caps: AudioCapability {
            sample_rates: vec![48_000],
            ambisonics: false,
            max_channels: 2,
        },
        feature_bits: CapabilityFlags::from_bits(0b101),
        max_datagram_size: 950,
        dplpmtud: true,
    };
    let (ack, resolution) = viewer_handle
        .negotiate_viewer_transport(&publisher_peer, client.connection(), viewer_caps, report)
        .await
        .expect("viewer negotiation");
    assert_eq!(ack.max_datagram_size, resolution.max_segment_datagram_size);
    assert_eq!(
        viewer_handle.transport_capabilities_hash(publisher_peer.id()),
        Some(resolution.capabilities_hash())
    );
    client.close().await;
}

#[cfg(feature = "quic")]
#[tokio::test(flavor = "multi_thread")]
async fn negotiate_transport_records_hashes() {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    use iroha_p2p::streaming::{StreamingServer, quic::TransportConfigSettings};
    use norito::streaming::CapabilityFlags;
    let settings = TransportConfigSettings::default();
    let server_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
    let server = StreamingServer::bind(server_addr, settings)
        .await
        .expect("bind server");
    let listen_addr = server.local_addr().expect("listen addr");
    let server_certificate_fingerprint = server.certificate_fingerprint();

    let publisher_keys = checked_random_ed25519_keypair();
    let viewer_keys = checked_random_keypair();
    let publisher_peer = make_peer(&publisher_keys, 21001);
    let viewer_peer = make_peer(&viewer_keys, 21002);

    let publisher_handle =
        StreamingHandle::new().with_capabilities(CapabilityFlags::from_bits(0b101));
    let viewer_handle = StreamingHandle::new().with_capabilities(CapabilityFlags::from_bits(0b101));

    let server_task = run_publisher_transport_negotiation(
        server.clone(),
        publisher_handle.clone(),
        viewer_peer.clone(),
    );
    let viewer_task = run_viewer_transport_negotiation(
        settings,
        listen_addr.port(),
        server_certificate_fingerprint,
        viewer_handle.clone(),
        publisher_peer.clone(),
    );

    tokio::join!(server_task, viewer_task);

    assert!(
        publisher_handle
            .transport_capabilities_hash(viewer_peer.id())
            .is_some()
    );
    assert!(
        viewer_handle
            .transport_capabilities_hash(publisher_peer.id())
            .is_some()
    );

    let mut manifest = sample_manifest();

    publisher_handle
        .apply_manifest_transport_capabilities(viewer_peer.id(), &mut manifest)
        .expect("apply transport hash");
    assert_eq!(
        manifest.transport_capabilities_hash,
        publisher_handle
            .transport_capabilities_hash(viewer_peer.id())
            .expect("publisher hash recorded")
    );
    viewer_handle
        .validate_manifest_transport_capabilities(publisher_peer.id(), &manifest)
        .expect("manifest matches negotiated capabilities");

    server.shutdown().await;
}

#[cfg(feature = "quic")]
#[test]
fn privacy_requirement_without_provider_rejected() {
    let handle = StreamingHandle::new().with_capabilities(CapabilityFlags::from_bits(0));
    let report = sample_capability_report(
        0xCA,
        CapabilityRole::Viewer,
        1,
        CapabilityFlags::from_bits(FEATURE_PRIVACY_REQUIRED),
    );
    let resolution = sample_resolution();
    let err = handle
        .build_capability_ack(&report, resolution)
        .expect_err("publisher without privacy provider must reject viewer");
    assert!(matches!(
        err,
        StreamingProcessError::PrivacyOverlayUnsupported
    ));
}

#[test]
fn publisher_rejects_bundled_manifest_without_support() {
    let handle = StreamingHandle::new();
    let mut manifest = sample_manifest();
    manifest.entropy_mode = EntropyMode::RansBundled;
    handle
        .ensure_manifest_entropy_mode_supported(&manifest)
        .expect("bundled manifests should be accepted when bundled support is required");
}

#[test]
fn bundled_manifest_without_checksum_rejected() {
    let handle = StreamingHandle::new();
    let mut manifest = sample_manifest();
    manifest.entropy_mode = EntropyMode::RansBundled;
    manifest.entropy_tables_checksum = None;
    let err = handle
        .ensure_manifest_entropy_mode_supported(&manifest)
        .expect_err("bundled manifests must carry a checksum");
    assert!(matches!(
        err,
        StreamingProcessError::ManifestEntropyTablesMismatch { .. }
    ));
}

#[test]
fn bundled_manifest_checksum_mismatch_rejected() {
    let mut handle = StreamingHandle::new();
    let codec = bundled_codec(actual::BundleAcceleration::None);
    handle
        .apply_codec_config(&codec)
        .expect("bundle tables should load");
    assert!(handle.entropy_mode.is_bundled(), "handle must be bundled");

    let mut manifest = sample_manifest();
    manifest.entropy_mode = EntropyMode::RansBundled;
    manifest.entropy_tables_checksum = Some(handle.bundle_tables_checksum());
    manifest
        .entropy_tables_checksum
        .as_mut()
        .expect("checksum set")[0] ^= 0xFF;
    assert!(
        manifest.entropy_mode.is_bundled(),
        "manifest must advertise bundled entropy mode"
    );
    assert_ne!(
        manifest.entropy_tables_checksum,
        Some(handle.bundle_tables_checksum()),
        "checksum mutation must differ"
    );

    let err = handle
        .ensure_manifest_entropy_mode_supported(&manifest)
        .expect_err("checksum should be enforced");
    assert!(matches!(
        err,
        StreamingProcessError::ManifestEntropyTablesMismatch { .. }
    ));
}

#[test]
fn viewer_requires_negotiated_bundled_capability() {
    let mut handle = StreamingHandle::new();
    let codec = bundled_codec(actual::BundleAcceleration::None);
    handle
        .apply_codec_config(&codec)
        .expect("bundle tables should load");
    let publisher_keys = checked_random_ed25519_keypair();
    let publisher_peer = make_peer(&publisher_keys, 19001);
    let resolution = sample_resolution();
    record_peer_capabilities(
        &handle,
        &publisher_peer,
        CapabilityRole::Publisher,
        resolution,
        CapabilityFlags::from_bits(0),
    );

    let mut manifest = sample_manifest();
    manifest.entropy_mode = EntropyMode::RansBundled;
    manifest.entropy_tables_checksum = Some(handle.bundle_tables_checksum());
    manifest.transport_capabilities_hash = resolution.capabilities_hash();

    let err = handle
        .validate_manifest_transport_capabilities(publisher_peer.id(), &manifest)
        .expect_err("viewer must reject bundled manifest without negotiated flag");
    assert!(matches!(
        err,
        StreamingProcessError::ManifestEntropyModeNotNegotiated { .. }
    ));
}

#[test]
fn viewer_requires_negotiated_bundle_acceleration() {
    let mut handle = StreamingHandle::new();
    let codec = bundled_codec(actual::BundleAcceleration::CpuSimd);
    handle
        .apply_codec_config(&codec)
        .expect("bundle tables should load");
    let publisher_keys = checked_random_ed25519_keypair();
    let publisher_peer = make_peer(&publisher_keys, 19011);
    let resolution = sample_resolution();
    record_peer_capabilities(
        &handle,
        &publisher_peer,
        CapabilityRole::Publisher,
        resolution,
        CapabilityFlags::from_bits(CapabilityFlags::FEATURE_ENTROPY_BUNDLED),
    );

    let mut manifest = sample_manifest();
    manifest.entropy_mode = EntropyMode::RansBundled;
    manifest.entropy_tables_checksum = Some(handle.bundle_tables_checksum());
    manifest.transport_capabilities_hash = resolution.capabilities_hash();

    let err = handle
        .validate_manifest_transport_capabilities(publisher_peer.id(), &manifest)
        .expect_err("viewer must reject bundled manifest without negotiated acceleration flag");
    assert!(matches!(
        err,
        StreamingProcessError::ManifestAccelerationNotNegotiated { .. }
    ));
}
