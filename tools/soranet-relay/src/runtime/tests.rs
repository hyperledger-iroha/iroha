// Relay runtime, authenticated VPN helper, and fail-closed persistence regressions.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capability::{
            GreaseEntry, KemAdvertisement, KemId, NegotiatedCapabilities, SignatureAdvertisement,
            SignatureId,
        },
        config::VpnConfig,
        constant_rate,
        privacy::{PrivacyAggregator, PrivacyConfig, ProxyPolicyEventBuffer},
    };
    use ed25519_dalek::SigningKey;
    use iroha_crypto::{
        SessionKey,
        soranet::{
            certificate::{
                CapabilityToggle, RelayCapabilityFlagsV1, RelayCertificateBundleV2,
                RelayCertificateV2, RelayEndpointV2, RelayRolesV2,
            },
            handshake::{
                DEFAULT_CLIENT_CAPABILITIES, HandshakeSuite, RuntimeParams as NoiseRuntimeParams,
                build_client_hello, update_suite_list,
            },
            pow,
            puzzle::{self, ChallengeBinding as PuzzleBinding, Parameters as PuzzleParameters},
        },
    };
    use iroha_data_model::{
        account::AccountId,
        soranet::{
            privacy_metrics::{
                SoranetPowFailureReasonV1, SoranetPrivacyModeV1, SoranetPrivacyThrottleScopeV1,
            },
            vpn::{VpnCellFlagsV1, VpnFlowLabelV1},
        },
    };

    #[cfg(windows)]
    use crate::tests::PrivateTestDir as TempDir;
    use rand::{SeedableRng, rngs::StdRng};
    use sorafs_orchestrator::soranet::circuit::{PRIVATE_READ_ALPN, quic::ReadIdentity};
    use soranet_pq::{MlDsaSuite, generate_mldsa_keypair_from_os as generate_mldsa_keypair};
    use std::{
        io::ErrorKind,
        num::NonZeroU32,
        path::Path,
        sync::{Arc, atomic::Ordering},
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    use tempfile::NamedTempFile;
    #[cfg(not(windows))]
    use tempfile::TempDir;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt, duplex},
        net::TcpStream,
    };

    pub(in crate::runtime) mod circuit;

    pub(super) const TEST_RELAY_ID: RelayId = [0xAB; 32];
    #[test]
    fn refused_exit_streams_have_stable_reasons() {
        let disabled = ExitStreamError::StreamDisabled {
            stream: "norito-stream",
        };
        assert_eq!(
            disabled.compliance_context(),
            (Some("norito-stream"), "stream_disabled")
        );
        let read = ExitStreamError::Read(io::Error::other("text of a peer"));
        assert_eq!(read.compliance_context(), (None, "route_frame_read"));
    }
    #[test]
    fn operational_tracing_omits_network_and_session_identifiers() {
        let sources = [
            include_str!("../runtime.rs"),
            include_str!("../circuit.rs"),
            include_str!("admission.rs"),
            include_str!("cover.rs"),
            include_str!("kaigi.rs"),
            include_str!("kaigi/hub.rs"),
            include_str!("kaigi/record.rs"),
            include_str!("kaigi/replays.rs"),
            include_str!("kaigi/revocations.rs"),
            include_str!("kaigi/session.rs"),
            include_str!("listener.rs"),
            include_str!("live_circuit.rs"),
            include_str!("measurement.rs"),
            include_str!("preauth.rs"),
            include_str!("service.rs"),
            include_str!("shutdown.rs"),
            include_str!("uptime.rs"),
            include_str!("strict_lane.rs"),
            include_str!("strict_mux.rs"),
            include_str!("strict_transport.rs"),
            include_str!("vpn_tunnel/backend.rs"),
            include_str!("vpn_tunnel/bridge.rs"),
            include_str!("vpn_tunnel/service.rs"),
            include_str!("vpn_tunnel/spool.rs"),
            include_str!("vpn_tunnel/store.rs"),
        ];
        for forbidden in [
            "remote = %remote",
            "peer = %peer",
            "neighbors = ?neighbors",
            "payload = %String::from_utf8_lossy",
            "session_id = %hex::encode",
            "channel = %",
            "route = %",
            "room = %",
            "backend = %",
            "exit_multiaddr = %",
            "target = %target_url",
            "measurement = %",
            "relay = %",
            "ignoring text frame from exit adapter: {text}",
        ] {
            assert!(
                sources.iter().all(|source| !source.contains(forbidden)),
                "operational tracing must not contain `{forbidden}`"
            );
        }
    }
    fn secure_test_tempfile() -> NamedTempFile {
        #[cfg(windows)]
        return crate::tests::private_test_tempfile();
        #[cfg(not(windows))]
        NamedTempFile::new_in(std::env::current_dir().expect("current test directory"))
            .expect("create private test file")
    }
    pub(super) fn secure_test_tempdir() -> TempDir {
        #[cfg(windows)]
        return crate::tests::private_test_tempdir_in(std::env::temp_dir());
        #[cfg(not(windows))]
        crate::tests::private_test_tempdir_in(
            std::env::current_dir().expect("current test directory"),
        )
    }
    #[test]
    fn unix_time_ms_saturates_pre_epoch_clock() {
        assert_eq!(unix_time_ms(UNIX_EPOCH - Duration::from_secs(1)), 0);
        assert_eq!(unix_time_ms(UNIX_EPOCH + Duration::from_millis(42)), 42);
    }
    #[test]
    fn handshake_frame_len_prefix_encodes_boundary() {
        assert_eq!(
            handshake_frame_len_prefix(MAX_HANDSHAKE_FRAME_LEN).expect("max frame fits"),
            u16::try_from(MAX_HANDSHAKE_FRAME_LEN)
                .expect("max frame length fits u16")
                .to_be_bytes()
        );
    }
    #[test]
    fn handshake_frame_len_prefix_rejects_oversized_payload_without_panic() {
        let err = handshake_frame_len_prefix(MAX_HANDSHAKE_FRAME_LEN + 1)
            .expect_err("oversized handshake frame must fail");
        assert!(matches!(
            err,
            HandshakeError::FrameTooLarge(length) if length == MAX_HANDSHAKE_FRAME_LEN + 1
        ));
    }
    #[test]
    fn handshake_byte_guard_does_not_touch_vpn_bytes() {
        let metrics = Arc::new(Metrics::new());
        let mut guard = HandshakeByteGuard::new(metrics.as_ref());
        guard.add(128);
        guard.finish();
        let snapshot = metrics.snapshot();
        assert_eq!(128, snapshot.handshake_bytes);
        assert_eq!(0, snapshot.vpn_bytes);
        assert_eq!(0, snapshot.vpn_ingress_bytes);
    }
    #[test]
    fn downgrade_detail_prefers_first_non_empty_warning() {
        let warnings = vec![
            CapabilityWarning {
                capability_type: 0x0203,
                message: "   ".to_string(),
            },
            CapabilityWarning {
                capability_type: 0x0102,
                message: "Client omitted suite_list capability despite relay marking it required"
                    .to_string(),
            },
        ];
        let slug = downgrade_detail_from_warnings(&warnings);
        assert_eq!(
            slug.as_deref(),
            Some("client_suite_list_missing"),
            "expected to sanitize suite_list warning"
        );
    }
    #[test]
    fn downgrade_detail_sanitizes_constant_rate_warning() {
        let warnings = vec![CapabilityWarning {
            capability_type: 0x0203,
            message: "Constant-rate capability missing on hop".to_string(),
        }];
        let slug = downgrade_detail_from_warnings(&warnings);
        assert_eq!(
            slug.as_deref(),
            Some("constant_rate_capability_missing_on_hop"),
            "constant-rate warnings should produce deterministic slug"
        );
    }
    fn in_memory_ticket_replays(capacity: usize) -> StdMutex<TicketReplayState> {
        let limits =
            TicketRevocationStoreLimits::new(capacity, Duration::from_secs(300)).expect("limits");
        let persisted = TicketRevocationStore::in_memory(limits).expect("replay store");
        StdMutex::new(TicketReplayState {
            persisted,
            pending: HashSet::new(),
            capacity,
        })
    }
    fn replay_test_ticket(marker: u8) -> PowTicket {
        let expires_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("test clock after Unix epoch")
            .as_secs()
            .saturating_add(60);
        PowTicket {
            version: PowTicket::VERSION,
            difficulty: 1,
            expires_at,
            client_nonce: [marker; 32],
            solution: [marker ^ 0xFF; 32],
        }
    }
    fn current_client_hello_frame(
        suite: HandshakeSuite,
        resume_hash: Option<&[u8]>,
    ) -> (Vec<u8>, Vec<u8>) {
        let capabilities = update_suite_list(&DEFAULT_CLIENT_CAPABILITIES, &[suite], true)
            .expect("encode current suite list");
        let mut params = NoiseRuntimeParams::soranet_defaults();
        params.client_capabilities = &capabilities;
        params.relay_capabilities = &capabilities;
        params.resume_hash = resume_hash;
        let mut rng = StdRng::seed_from_u64(0x534f_5241_4e45_5401);
        let (frame, _state) = build_client_hello(&params, &mut rng)
            .expect("crypto engine must build current ClientHello");
        (frame, capabilities)
    }
    fn matching_server_capabilities(client_capabilities: &[u8]) -> ServerCapabilities {
        let advertised = parse_client_advertisement(client_capabilities)
            .expect("crypto capability fixture must parse in the relay");
        ServerCapabilities::new(
            advertised.kem,
            advertised.signatures,
            advertised.padding.expect("fixture advertises padding"),
            advertised.transcript_commit,
            0x01,
            advertised.constant_rate,
        )
    }
    #[test]
    fn relay_preflight_accepts_current_nk2_and_nk3_client_hello_frames() {
        for suite in [
            HandshakeSuite::Nk2Hybrid,
            HandshakeSuite::Nk3PqForwardSecure,
        ] {
            let (frame, capabilities) = current_client_hello_frame(suite, None);
            let current_wire_type = match suite {
                HandshakeSuite::Nk2Hybrid => 0x11,
                HandshakeSuite::Nk3PqForwardSecure => 0x21,
            };
            assert_eq!(frame.first().copied(), Some(current_wire_type));
            let server_capabilities = matching_server_capabilities(&capabilities);
            let preflight = preflight_client_hello(&frame, &server_capabilities)
                .unwrap_or_else(|error| panic!("relay rejected current {suite} frame: {error}"));
            assert_eq!(preflight.metadata.handshake_suite(), suite);
            assert_eq!(
                preflight.metadata.client_capabilities(),
                capabilities.as_slice()
            );
            assert_eq!(
                preflight.negotiated.kem.id.code(),
                preflight.metadata.kem_id()
            );
        }
    }
    #[test]
    fn relay_preflight_rejects_strict_constant_rate_without_downgrading() {
        let (frame, capabilities) = current_client_hello_frame(HandshakeSuite::Nk2Hybrid, None);
        let mut server_capabilities = matching_server_capabilities(&capabilities);
        server_capabilities.constant_rate = Some(capability::ConstantRateCapability {
            version: 1,
            mode: ConstantRateMode::Strict,
            cell_bytes: constant_rate::CONSTANT_RATE_CELL_BYTES as u16,
        });

        assert!(matches!(
            preflight_client_hello(&frame, &server_capabilities),
            Err(HandshakeError::StrictConstantRateUnavailable)
        ));

        server_capabilities.constant_rate = Some(capability::ConstantRateCapability {
            version: 1,
            mode: ConstantRateMode::BestEffort,
            cell_bytes: constant_rate::CONSTANT_RATE_CELL_BYTES as u16,
        });
        let negotiated = preflight_client_hello(&frame, &server_capabilities)
            .expect("best-effort cover mode remains admissible")
            .negotiated
            .constant_rate
            .expect("server best-effort mode must be negotiated");
        assert_eq!(negotiated.mode, ConstantRateMode::BestEffort);
    }

    #[test]
    fn admission_transcript_commits_to_the_exact_client_hello() {
        let (without_resume, _) = current_client_hello_frame(HandshakeSuite::Nk2Hybrid, None);
        let (with_resume, _) =
            current_client_hello_frame(HandshakeSuite::Nk2Hybrid, Some(&[0x44; 32]));
        let first = pow::derive_admission_transcript(&without_resume);
        assert_eq!(
            first,
            pow::derive_admission_transcript(&without_resume),
            "the same client hello must derive the same binding"
        );
        assert_ne!(
            first,
            pow::derive_admission_transcript(&with_resume),
            "changing any client hello field must change the admission binding"
        );
    }
    #[test]
    fn rejected_admission_never_runs_expensive_handshake() {
        let expensive_ran = std::cell::Cell::new(false);
        let result = continue_after_admission::<()>(
            Err(HandshakeError::ReplayStore("rejected".to_owned())),
            || {
                expensive_ran.set(true);
                Ok(())
            },
        );
        assert!(matches!(
            result,
            Err(HandshakeError::ReplayStore(message)) if message == "rejected"
        ));
        assert!(
            !expensive_ran.get(),
            "ML-KEM handshake work must stay behind admission"
        );
    }
    #[test]
    fn the_general_listener_ignores_private_read_endpoints() {
        let endpoint = |name: &str, priority, tags: &[&str]| RelayEndpointV2 {
            quic_multiaddr: format!("/dns/{name}/udp/443/quic"),
            tls_server_name: name.to_owned(),
            tls_spki_sha256: [priority; 32],
            priority,
            tags: tags.iter().map(|tag| (*tag).to_owned()).collect(),
        };
        let reads = endpoint("a.test", 0, &["public", "private-read"]);
        let second = endpoint("c.test", 1, &["public"]);
        let first = endpoint("b.test", 1, &["public"]);
        assert_eq!(
            select_circuit_endpoint(&[reads.clone(), second, first.clone()]),
            Some(&first)
        );
        assert_eq!(select_circuit_endpoint(&[reads]), None);
    }
    #[tokio::test]
    async fn a_busy_admission_gate_delays_a_handshake_and_does_not_refuse_it() {
        let gate = Arc::new(Semaphore::new(1));
        let held = Arc::clone(&gate)
            .try_acquire_owned()
            .expect("test gate permit");
        let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let work = || {
            let ran = Arc::clone(&ran);
            run_blocking_admission_work_with_gate(Arc::clone(&gate), move || {
                ran.fetch_add(1, Ordering::AcqRel);
                Ok(())
            })
        };
        let mut waiting = std::pin::pin!(work());
        let short = Duration::from_millis(20);
        assert!(
            tokio::time::timeout(short, &mut waiting).await.is_err(),
            "the handshake waits for a verifier"
        );
        assert!(
            tokio::time::timeout(short, work()).await.is_err(),
            "so does the next one, until its deadline"
        );
        assert_eq!(ran.load(Ordering::Acquire), 0);
        drop(held);
        waiting.await.expect("the first handshake gets its turn");
        assert_eq!(
            ran.load(Ordering::Acquire),
            1,
            "a handshake that gave up runs no work"
        );
        assert_eq!(gate.available_permits(), 1);
    }
    #[tokio::test]
    async fn cancelled_admission_future_does_not_release_a_running_worker_permit() {
        let gate = Arc::new(Semaphore::new(1));
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let worker_gate = Arc::clone(&gate);
        let task = tokio::spawn(async move {
            run_blocking_admission_work_with_gate(worker_gate, move || {
                let _ = started_tx.send(());
                release_rx.recv().expect("test releases blocking worker");
                Ok(())
            })
            .await
        });
        started_rx.await.expect("blocking worker started");
        task.abort();
        let _ = task.await;
        assert!(
            Arc::clone(&gate).try_acquire_owned().is_err(),
            "cancelling the request must not free physical crypto capacity"
        );
        release_tx.send(()).expect("release blocking worker");
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                if let Ok(permit) = Arc::clone(&gate).try_acquire_owned() {
                    drop(permit);
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("worker releases its permit after physical completion");
    }
    #[test]
    fn verify_puzzle_ticket_requires_binding_and_consumes_once() {
        let params = PuzzleParameters::try_new(
            NonZeroU32::new(puzzle::MIN_MEMORY_KIB).expect("non-zero memory"),
            NonZeroU32::new(1).expect("non-zero iterations"),
            NonZeroU32::new(1).expect("non-zero lanes"),
            1,
            Duration::from_secs(180),
            Duration::from_secs(45),
        )
        .expect("test puzzle parameters must be valid");
        let descriptor = vec![0xD4; 32];
        let relay_id = vec![0xC3; 32];
        let admission_transcript = [0x9Au8; 32];
        let mut rng = StdRng::from_seed([0x5Au8; 32]);
        let replays = in_memory_ticket_replays(4);
        let binding = PuzzleBinding::new(&descriptor, &relay_id, &admission_transcript);
        let ticket = puzzle::mint_ticket(&params, &binding, Duration::from_secs(120), &mut rng)
            .expect("mint transcript-bound ticket");
        verify_puzzle_ticket_binding(
            &ticket,
            &params,
            &descriptor,
            &relay_id,
            &admission_transcript,
            &replays,
        )
        .expect("ticket should verify with matching admission transcript");
        assert!(matches!(
            verify_puzzle_ticket_binding(
                &ticket,
                &params,
                &descriptor,
                &relay_id,
                &admission_transcript,
                &replays,
            ),
            Err(HandshakeError::Pow(pow::Error::Replay))
        ));
        let mismatched = [0x44u8; 32];
        let mismatched_replays = in_memory_ticket_replays(4);
        let mismatched_ticket =
            puzzle::mint_ticket(&params, &binding, Duration::from_secs(120), &mut rng)
                .expect("mint second ticket");
        let err = verify_puzzle_ticket_binding(
            &mismatched_ticket,
            &params,
            &descriptor,
            &relay_id,
            &mismatched,
            &mismatched_replays,
        )
        .expect_err("mismatched admission transcript must fail verification");
        match err {
            HandshakeError::Puzzle(puzzle::Error::InvalidSolution) => {}
            other => panic!("unexpected puzzle verification error: {other:?}"),
        }
    }
    #[test]
    fn verify_signed_puzzle_ticket_authenticates_argon2_and_consumes_shared_identity() {
        let params = PuzzleParameters::try_new(
            NonZeroU32::new(puzzle::MIN_MEMORY_KIB).expect("non-zero memory"),
            NonZeroU32::new(1).expect("non-zero iterations"),
            NonZeroU32::new(1).expect("non-zero lanes"),
            1,
            Duration::from_secs(180),
            Duration::from_secs(45),
        )
        .expect("test puzzle parameters must be valid");
        let descriptor = [0xB4; 32];
        let relay_id = [0xA3; 32];
        let transcript = [0x8A; 32];
        let binding = PuzzleBinding::new(&descriptor, &relay_id, &transcript);
        let mut rng = StdRng::from_seed([0x6A; 32]);
        let ticket = puzzle::mint_ticket(&params, &binding, Duration::from_secs(120), &mut rng)
            .expect("mint Argon2 ticket");
        let keypair = generate_mldsa_keypair(MlDsaSuite::MlDsa44).expect("generate signing key");
        let signed = SignedTicket::sign(ticket, &relay_id, &transcript, keypair.secret_key())
            .expect("sign Argon2 ticket");
        let replays = in_memory_ticket_replays(4);

        verify_signed_puzzle_ticket_binding(
            &signed,
            keypair.public_key(),
            &params,
            &descriptor,
            &relay_id,
            &transcript,
            &replays,
        )
        .expect("signed Argon2 ticket verifies");
        assert!(matches!(
            verify_signed_puzzle_ticket_binding(
                &signed,
                keypair.public_key(),
                &params,
                &descriptor,
                &relay_id,
                &transcript,
                &replays,
            ),
            Err(HandshakeError::Pow(pow::Error::Replay))
        ));

        let mut persisted = replays.lock().expect("replay state");
        assert!(
            persisted
                .persisted
                .is_ticket_payload_revoked(&signed.ticket, SystemTime::now())
                .expect("query replay identity"),
            "signed and raw presentations must share the underlying ticket identity"
        );
    }
    #[test]
    fn verify_puzzle_ticket_rejects_wrong_relay_binding() {
        let params = PuzzleParameters::try_new(
            NonZeroU32::new(4_096).expect("non-zero memory"),
            NonZeroU32::new(1).expect("non-zero iterations"),
            NonZeroU32::new(1).expect("non-zero lanes"),
            5,
            Duration::from_secs(120),
            Duration::from_secs(30),
        )
        .expect("test puzzle parameters must be valid");
        let descriptor = vec![0x51; 32];
        let relay_id = vec![0x42; 32];
        let admission_transcript = [0x24u8; 32];
        let mut rng = StdRng::from_seed([0x91u8; 32]);
        let binding = PuzzleBinding::new(&descriptor, &relay_id, &admission_transcript);
        let ticket = puzzle::mint_ticket(&params, &binding, Duration::from_secs(50), &mut rng)
            .expect("mint ticket with relay binding");
        let mismatched_relay = vec![0x99; 32];
        let replays = in_memory_ticket_replays(4);
        let err = verify_puzzle_ticket_binding(
            &ticket,
            &params,
            &descriptor,
            &mismatched_relay,
            &admission_transcript,
            &replays,
        )
        .expect_err("relay mismatch must fail verification");
        match err {
            HandshakeError::Puzzle(puzzle::Error::InvalidSolution) => {}
            other => panic!("unexpected puzzle verification error: {other:?}"),
        }
    }
    #[test]
    fn relay_ticket_replay_is_rejected_after_store_reload() {
        let dir = secure_test_tempdir();
        let path = dir.path().join("relay-ticket-replays.norito");
        let limits = TicketRevocationStoreLimits::new(4, Duration::from_secs(300)).expect("limits");
        let params = PuzzleParameters::try_new(
            NonZeroU32::new(4_096).expect("non-zero memory"),
            NonZeroU32::new(1).expect("non-zero iterations"),
            NonZeroU32::new(1).expect("non-zero lanes"),
            1,
            Duration::from_secs(180),
            Duration::from_secs(30),
        )
        .expect("test puzzle parameters must be valid");
        let descriptor = [0x35; 32];
        let relay_id = [0x46; 32];
        let transcript = [0x57; 32];
        let binding = PuzzleBinding::new(&descriptor, &relay_id, &transcript);
        let mut rng = StdRng::from_seed([0x68; 32]);
        let ticket = puzzle::mint_ticket(&params, &binding, Duration::from_secs(60), &mut rng)
            .expect("mint ticket");
        let persisted =
            TicketRevocationStore::load(&path, limits, SystemTime::now()).expect("load store");
        let replays = StdMutex::new(TicketReplayState {
            persisted,
            pending: HashSet::new(),
            capacity: limits.max_entries,
        });
        verify_puzzle_ticket_binding(
            &ticket,
            &params,
            &descriptor,
            &relay_id,
            &transcript,
            &replays,
        )
        .expect("first ticket use");
        drop(replays);
        let persisted =
            TicketRevocationStore::load(&path, limits, SystemTime::now()).expect("reload store");
        let reloaded = StdMutex::new(TicketReplayState {
            persisted,
            pending: HashSet::new(),
            capacity: limits.max_entries,
        });
        assert!(matches!(
            verify_puzzle_ticket_binding(
                &ticket,
                &params,
                &descriptor,
                &relay_id,
                &transcript,
                &reloaded,
            ),
            Err(HandshakeError::Pow(pow::Error::Replay))
        ));
    }
    #[test]
    fn full_replay_store_rejects_before_costly_ticket_verification() {
        let replays = in_memory_ticket_replays(1);
        let first = replay_test_ticket(0x44);
        let second = replay_test_ticket(0x45);
        verify_and_consume_ticket(&first, &replays, || Ok(())).expect("consume first");
        let costly_verify_ran = std::cell::Cell::new(false);
        let err = verify_and_consume_ticket(&second, &replays, || {
            costly_verify_ran.set(true);
            Ok(())
        })
        .expect_err("capacity must fail closed");
        assert!(matches!(err, HandshakeError::ReplayStore(_)));
        assert!(
            !costly_verify_ran.get(),
            "capacity gate must run before Argon2 or ML-KEM work"
        );
    }
    #[test]
    fn concurrent_duplicate_ticket_is_rejected_while_first_use_is_pending() {
        let replays = Arc::new(in_memory_ticket_replays(2));
        let ticket = replay_test_ticket(0x74);
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let first_replays = Arc::clone(&replays);
        let first_ticket_bytes = ticket.to_bytes();
        let first_ticket = pow::Ticket::parse(first_ticket_bytes.as_ref())
            .expect("parse a second owned ticket for the concurrency test");
        let first = std::thread::spawn(move || {
            verify_and_consume_ticket(&first_ticket, first_replays.as_ref(), || {
                entered_tx.send(()).expect("signal pending verification");
                release_rx.recv().expect("release pending verification");
                Ok(())
            })
        });
        entered_rx.recv().expect("first verification entered");
        let second_verify_ran = std::cell::Cell::new(false);
        let duplicate = verify_and_consume_ticket(&ticket, replays.as_ref(), || {
            second_verify_ran.set(true);
            Ok(())
        })
        .expect_err("concurrent duplicate must fail");
        assert!(matches!(duplicate, HandshakeError::Pow(pow::Error::Replay)));
        assert!(
            !second_verify_ran.get(),
            "duplicate must be rejected before verification work"
        );
        release_tx.send(()).expect("release first verification");
        first
            .join()
            .expect("first verification thread")
            .expect("first ticket use succeeds");
    }
    #[test]
    fn pow_failure_reason_labels_signature_and_absent_key_cases() {
        let signature = pow::Error::InvalidSignature;
        assert_eq!(
            pow_failure_reason(&signature),
            SoranetPowFailureReasonV1::SignatureInvalid
        );
        let malformed = pow::Error::Malformed("signed ticket payload".to_string());
        assert_eq!(
            pow_failure_reason(&malformed),
            SoranetPowFailureReasonV1::UnsupportedVersion
        );
        let overflow = pow::Error::ExpiryTimestampOverflow(u64::MAX);
        assert_eq!(
            pow_failure_reason(&overflow),
            SoranetPowFailureReasonV1::ClockError
        );
    }

    #[test]
    fn puzzle_failure_reason_preserves_policy_diagnostics() {
        assert_eq!(
            puzzle_failure_reason(&puzzle::Error::DifficultyMismatch {
                ticket: 4,
                required: 6,
            }),
            SoranetPowFailureReasonV1::DifficultyMismatch
        );
        assert_eq!(
            puzzle_failure_reason(&puzzle::Error::Expired(10, 11)),
            SoranetPowFailureReasonV1::Expired
        );
        assert_eq!(
            puzzle_failure_reason(&puzzle::Error::ExpiryWindowTooSmall(Duration::from_secs(
                30
            ))),
            SoranetPowFailureReasonV1::TtlTooShort
        );
    }
    struct LoadedTestConfig {
        config: RelayConfig,
        _replay_directory: TempDir,
    }
    fn fixture_path_json(path: &Path) -> String {
        norito::json::to_json(path.to_str().expect("UTF-8 test path")).expect("encode path")
    }
    #[test]
    fn config_fixture_paths_preserve_windows_separators() {
        let path = r"C:\relay\new\test.pem";
        let json = fixture_path_json(Path::new(path));
        assert_eq!(norito::json::from_str::<String>(&json).unwrap(), path);
    }
    fn load_config(json: &str) -> LoadedTestConfig {
        let file = secure_test_tempfile();
        std::fs::write(file.path(), json).expect("write config");
        let mut config = RelayConfig::load(file.path()).expect("load config");
        let replay_directory = secure_test_tempdir();
        let default_replay_path = config::PowConfig::default().revocation_store_path;
        if config.pow_config().revocation_store_path == default_replay_path {
            config
                .pow
                .as_mut()
                .expect("PoW defaults applied")
                .revocation_store_path = replay_directory.path().join("ticket-replays.norito");
        }
        LoadedTestConfig {
            config,
            _replay_directory: replay_directory,
        }
    }
    fn sample_keypair(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
            .expect("derive relay runtime fixture account key")
    }
    fn sample_account(seed: u8) -> AccountId {
        AccountId::new(sample_keypair(seed).public_key().clone())
    }
    #[test]
    fn fixture_key_helpers_use_checked_seed_derivation() {
        let (public_key, _) = KeyPair::try_from_seed(vec![0x21; 32], Algorithm::Ed25519)
            .expect("derive relay runtime fixture account key")
            .into_parts();
        assert_eq!(sample_account(0x21), AccountId::new(public_key));
    }
    /// Key of the compliance log of a test relay. The relay refuses a key of equal bytes.
    pub(super) const COMPLIANCE_KEY: [u8; 32] = *b"relay test key of compliance log";
    /// A compliance log in `directory`, which must be owner-private, and the path of its file.
    pub(super) fn compliance_log_in(directory: &Path) -> (Arc<ComplianceLogger>, PathBuf) {
        let key = directory.join("compliance.key");
        #[cfg(windows)]
        drop(iroha_fs::RetainedFile::create_new_private(&key).expect("create key file"));
        std::fs::write(&key, hex::encode(COMPLIANCE_KEY)).expect("write key file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600))
                .expect("protect key file");
        }
        let path = directory.join("compliance.jsonl");
        let config = config::ComplianceConfig {
            enable: true,
            log_path: Some(path.clone()),
            hash_salt_path: Some(key),
            ..config::ComplianceConfig::default()
        };
        let log = ComplianceLogger::from_config(&config, Arc::default())
            .expect("open compliance log")
            .expect("enabled compliance log");
        (Arc::new(log), path)
    }
    /// The records of `event` in a compliance log.
    pub(super) fn compliance_records(path: &Path, event: &str) -> Vec<norito::json::Value> {
        std::fs::read_to_string(path)
            .expect("read compliance log")
            .lines()
            .map(|line| norito::json::from_str(line).expect("compliance record"))
            .filter(|record: &norito::json::Value| record["event"].as_str() == Some(event))
            .collect()
    }
    struct CertificateTestFixture {
        identity_seed: [u8; 32],
        descriptor_commit: [u8; 32],
        bundle: RelayCertificateBundleV2,
        bundle_file: NamedTempFile,
        manifest_file: NamedTempFile,
        issuer_ed25519_hex: String,
        issuer_mldsa_hex: String,
    }
    impl CertificateTestFixture {
        fn new() -> Self {
            Self::with_valid_until(i64::MAX)
        }
        fn with_valid_until(valid_until: i64) -> Self {
            Self::with_valid_until_and_spki(valid_until, [0xA5; 32])
        }
        fn with_spki(tls_spki_sha256: [u8; 32]) -> Self {
            Self::with_valid_until_and_spki(i64::MAX, tls_spki_sha256)
        }
        fn with_identity_seed(identity_seed: [u8; 32]) -> Self {
            Self::with_parameters(i64::MAX, [0xA5; 32], identity_seed)
        }
        fn with_valid_until_and_spki(valid_until: i64, tls_spki_sha256: [u8; 32]) -> Self {
            Self::with_parameters(valid_until, tls_spki_sha256, [0x11; 32])
        }
        fn with_parameters(
            valid_until: i64,
            tls_spki_sha256: [u8; 32],
            identity_seed: [u8; 32],
        ) -> Self {
            let descriptor_commit = [0xAB; 32];
            let identity_seed_hex = hex::encode(identity_seed);
            let identity_signing = SigningKey::from_bytes(&identity_seed);
            let identity_public = identity_signing.verifying_key();
            let identity_public_bytes = identity_public.to_bytes();
            let relay_mldsa_keys = generate_mldsa_keypair(MlDsaSuite::MlDsa65)
                .expect("ML-DSA keypair generation should succeed");
            let relay_mldsa_private_hex = hex::encode(relay_mldsa_keys.secret_key());
            let certificate = RelayCertificateV2 {
                relay_id: identity_public_bytes,
                identity_ed25519: identity_public_bytes,
                identity_mldsa65: relay_mldsa_keys.public_key.clone(),
                descriptor_commit,
                roles: RelayRolesV2 {
                    entry: true,
                    middle: true,
                    exit: false,
                },
                guard_weight: 25,
                bandwidth_bytes_per_sec: 1_000_000,
                reputation_weight: 50,
                endpoints: vec![RelayEndpointV2 {
                    quic_multiaddr: "/dns/relay.test/udp/443/quic".to_string(),
                    tls_server_name: "relay.test".to_string(),
                    tls_spki_sha256,
                    priority: 0,
                    tags: vec!["norito".to_string()],
                }],
                capability_flags: RelayCapabilityFlagsV1::new(
                    CapabilityToggle::Enabled,
                    CapabilityToggle::Disabled,
                    CapabilityToggle::Enabled,
                    CapabilityToggle::Disabled,
                ),
                handshake_suites: vec![
                    HandshakeSuite::Nk3PqForwardSecure,
                    HandshakeSuite::Nk2Hybrid,
                ],
                published_at: 1,
                valid_after: 1,
                valid_until,
                directory_hash: [0x66; 32],
                issuer_fingerprint: [0x77; 32],
            };
            let issuer_seed = [0x99; 32];
            let issuer_signing = SigningKey::from_bytes(&issuer_seed);
            let issuer_mldsa_keys = generate_mldsa_keypair(MlDsaSuite::MlDsa65)
                .expect("ML-DSA keypair generation should succeed");
            let bundle = certificate
                .issue(&issuer_signing, issuer_mldsa_keys.secret_key())
                .expect("issue certificate");
            let bundle_file = secure_test_tempfile();
            std::fs::write(
                bundle_file.path(),
                bundle
                    .try_to_cbor()
                    .expect("sample relay bundle should encode"),
            )
            .expect("write bundle");
            let manifest_file = secure_test_tempfile();
            std::fs::write(
                manifest_file.path(),
                format!(
                    r#"{{
                        "version": 1,
                        "identity": {{
                            "ed25519_private_key_hex": "{}",
                            "mldsa65_private_key_hex": "{}"
                        }}
                    }}"#,
                    identity_seed_hex, relay_mldsa_private_hex,
                ),
            )
            .expect("write manifest");
            let issuer_ed25519_hex = hex::encode(issuer_signing.verifying_key().to_bytes());
            let issuer_mldsa_hex = hex::encode(issuer_mldsa_keys.public_key());
            Self {
                identity_seed,
                descriptor_commit,
                bundle,
                bundle_file,
                manifest_file,
                issuer_ed25519_hex,
                issuer_mldsa_hex,
            }
        }
        fn certificate_config_json(&self) -> String {
            format!(
                r#"{{
                    "bundle_path": {},
                    "issuer_ed25519_hex": "{}",
                    "issuer_mldsa_hex": "{}"
                }}"#,
                fixture_path_json(self.bundle_file.path()),
                self.issuer_ed25519_hex,
                self.issuer_mldsa_hex,
            )
        }
        fn handshake_config_json(&self, manifest_path: &Path) -> String {
            format!(
                r#"{{
                    "descriptor_manifest_path": {},
                    "certificate": {}
                }}"#,
                fixture_path_json(manifest_path),
                self.certificate_config_json(),
            )
        }
    }
    #[test]
    fn generates_self_signed_config() {
        let config = RelayRuntime::self_signed_server_config("relay.test");
        assert!(config.is_ok());
    }
    #[test]
    fn relay_quic_server_applies_first_release_resource_limits() {
        let config = RelayRuntime::self_signed_server_config("relay.test")
            .expect("build relay QUIC configuration");
        let rendered = format!("{config:?}");
        for expected in [
            "max_concurrent_bidi_streams: 1",
            "max_concurrent_uni_streams: 0",
            "max_idle_timeout: Some(30000)",
            "stream_receive_window: 262144",
            "receive_window: 131074",
            "send_window: 4194304",
            "crypto_buffer_size: 65536",
            "allow_spin: false",
            "datagram_receive_buffer_size: Some(0)",
            "datagram_send_buffer_size: 65536",
            "migration: false",
            "max_incoming: 64",
            "incoming_buffer_size: 65536",
            "incoming_buffer_size_total: 4194304",
        ] {
            assert!(
                rendered.contains(expected),
                "missing `{expected}` in QUIC config: {rendered}"
            );
        }
    }

    pub(super) fn strict_test_identity(pin: [u8; 32]) -> RelayRuntime {
        let fixture = CertificateTestFixture::with_spki(pin);
        let cfg = load_config(&format!(
            r#"{{"mode":"Entry","listen":"127.0.0.1:0","handshake":{}}}"#,
            fixture.handshake_config_json(fixture.manifest_file.path())
        ));
        RelayRuntime::new_for_test(cfg.config).expect("signed relay fixture")
    }

    pub(super) async fn strict_test_quic_pair() -> (Endpoint, Endpoint, Connection, Connection) {
        let client = Endpoint::client(
            "127.0.0.1:0"
                .parse()
                .expect("parse client loopback address"),
        )
        .expect("bind QUIC client endpoint");
        strict_test_quic_pair_with_client(client).await
    }

    /// The production transport of a strict relay, at both ends.
    pub(super) async fn strict_test_quic_pair_with_client(
        client: Endpoint,
    ) -> (Endpoint, Endpoint, Connection, Connection) {
        test_quic_pair(client, true, RelayRuntime::quic_transport_config(true)).await
    }

    fn test_certificate() -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["relay.test".to_owned()])
                .expect("generate test certificate");
        let key =
            PrivateKeyDer::try_from(signing_key.serialize_der()).expect("encode test private key");
        (cert.der().clone(), key)
    }

    /// A relay endpoint, and `client` with the trust and the transport to reach it.
    pub(super) fn test_quic_endpoints(
        client: Endpoint,
        strict_relay: bool,
        client_transport: Arc<TransportConfig>,
    ) -> (Endpoint, Endpoint) {
        let (certificate, key) = test_certificate();
        let config = RelayRuntime::server_config(vec![certificate.clone()], key, strict_relay)
            .expect("build relay QUIC configuration");
        listener_and_client(
            config,
            certificate,
            SORANET_QUIC_ALPN,
            client,
            client_transport,
        )
    }

    fn listener_and_client(
        server_config: quinn::ServerConfig,
        certificate: CertificateDer<'static>,
        alpn: &[u8],
        mut client: Endpoint,
        client_transport: Arc<TransportConfig>,
    ) -> (Endpoint, Endpoint) {
        let server = Endpoint::server(
            server_config,
            "127.0.0.1:0".parse().expect("parse loopback address"),
        )
        .expect("bind relay QUIC endpoint");

        let mut roots = rustls::RootCertStore::empty();
        roots
            .add(certificate)
            .expect("trust test relay certificate");
        let mut client_tls = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .expect("test TLS 1.3 provider")
        .with_root_certificates(roots)
        .with_no_client_auth();
        client_tls.alpn_protocols = vec![alpn.to_vec()];
        let client_crypto = quinn::crypto::rustls::QuicClientConfig::try_from(client_tls)
            .expect("build QUIC client crypto");
        let mut client_config = quinn::ClientConfig::new(Arc::new(client_crypto));
        client_config.transport_config(client_transport);
        client.set_default_client_config(client_config);
        (server, client)
    }

    /// The first attempt from a validated address. The relay answers every other one with a retry.
    /// A client causes more than one of them if it repeats its first packet before the retry
    /// arrives, so the second attempt is not always the validated one.
    pub(super) async fn validated_attempt(server: &Endpoint) -> Incoming {
        let validated = async {
            loop {
                let incoming = server.accept().await.expect("open relay endpoint");
                if let Some(validated) = RelayRuntime::require_validated_quic_address(incoming) {
                    return validated;
                }
            }
        };
        timeout(Duration::from_secs(10), validated)
            .await
            .expect("validated connection attempt timed out")
    }

    /// One validated connection between `client` and a relay endpoint.
    pub(super) async fn test_quic_pair(
        client: Endpoint,
        strict_relay: bool,
        client_transport: Arc<TransportConfig>,
    ) -> (Endpoint, Endpoint, Connection, Connection) {
        let (server, client) = test_quic_endpoints(client, strict_relay, client_transport);
        validated_pair(server, client).await
    }

    async fn validated_pair(
        server: Endpoint,
        client: Endpoint,
    ) -> (Endpoint, Endpoint, Connection, Connection) {
        let connecting = client
            .connect(server.local_addr().expect("relay address"), "relay.test")
            .expect("start QUIC connection");
        let client_task = tokio::spawn(connecting);
        let server_connecting = validated_attempt(&server)
            .await
            .accept()
            .expect("accept validated connection");
        let (server_connection, client_connection) = timeout(Duration::from_secs(10), async {
            let (server_result, client_result) = tokio::join!(server_connecting, client_task);
            (
                server_result.expect("server QUIC handshake"),
                client_result
                    .expect("client task")
                    .expect("client QUIC handshake"),
            )
        })
        .await
        .expect("validated QUIC handshake timed out");
        (server, client, server_connection, client_connection)
    }

    /// The holder of a reusable token passes the address check without a retry.
    #[tokio::test]
    async fn no_listener_gives_out_a_token_that_replaces_the_retry() {
        let (certificate, key) = test_certificate();
        let chain = vec![certificate.clone()];
        let general = RelayRuntime::server_config(chain.clone(), key.clone_key(), false)
            .expect("build relay QUIC configuration");
        let private = ReadIdentity::new(chain, key)
            .expect("private-read identity")
            .server_config();
        for (config, alpn) in [(general, SORANET_QUIC_ALPN), (private, PRIVATE_READ_ALPN)] {
            let client = Endpoint::client(SocketAddr::from(([127, 0, 0, 1], 0)))
                .expect("bind QUIC client endpoint");
            let transport = Arc::new(TransportConfig::default());
            let (server, client) =
                listener_and_client(config, certificate.clone(), alpn, client, transport);
            let (_server, _client, relay, connection) = validated_pair(server, client).await;
            // Quinn sends its tokens ahead of all stream data, so the answer comes after them.
            let ask = async {
                let (mut question, mut answer) = connection.open_bi().await.expect("stream");
                question.write_all(b"?").await.expect("question");
                answer.read_to_end(1).await.expect("answer")
            };
            let reply = async {
                let (mut answer, question) = relay.accept_bi().await.expect("stream");
                answer.write_all(b"!").await.expect("answer");
                answer.finish().expect("end of the answer");
                question
            };
            let (answer, _question) =
                timeout(Duration::from_secs(10), async { tokio::join!(ask, reply) })
                    .await
                    .expect("exchange timed out");
            assert_eq!(answer, b"!");
            let received = connection.stats().frame_rx;
            assert_ne!(received.handshake_done, 0);
            assert_eq!(received.new_token, 0);
        }
    }

    #[tokio::test]
    async fn relay_quic_address_gate_requires_retry_validation() {
        let loopback = SocketAddr::from(([127, 0, 0, 1], 0));
        let dialer = Endpoint::client(loopback).expect("bind QUIC client endpoint");
        let transport = Arc::new(TransportConfig::default());
        let (server, client) = test_quic_endpoints(dialer, false, transport);
        let relay = server.local_addr().expect("relay address");

        // The first packet of a client whose relay never answers.
        let silent = tokio::net::UdpSocket::bind(loopback).await.expect("bind");
        let _unanswered = client
            .connect(silent.local_addr().expect("silent address"), "relay.test")
            .expect("start QUIC connection");
        let mut first = [0; 2_048];
        let length = timeout(Duration::from_secs(10), silent.recv(&mut first))
            .await
            .expect("first packet timed out")
            .expect("first packet");
        let first = &first[..length];
        // Each copy of it is an attempt of its own. It gets a retry and leaves nothing behind.
        let repeating = tokio::net::UdpSocket::bind(loopback).await.expect("bind");
        for _ in 0..2 {
            repeating.send_to(first, relay).await.expect("send");
            let repeated = timeout(Duration::from_secs(10), server.accept())
                .await
                .expect("repeated attempt timed out")
                .expect("repeated attempt");
            assert!(!repeated.remote_address_validated());
            assert!(RelayRuntime::require_validated_quic_address(repeated).is_none());
            let mut answer = [0; 2_048];
            timeout(Duration::from_secs(10), repeating.recv(&mut answer))
                .await
                .expect("retry timed out")
                .expect("retry");
            assert_eq!(answer[0] & 0xf0, 0xf0, "a QUIC retry packet");
            assert_eq!(server.open_connections(), 0);
        }

        // One more copy arrives before the client that answers its retry.
        repeating.send_to(first, relay).await.expect("send");
        let connecting = client
            .connect(relay, "relay.test")
            .expect("start QUIC connection");
        let client_task = tokio::spawn(connecting);
        let retried = validated_attempt(&server).await;
        assert!(retried.remote_address_validated());
        assert_eq!(
            retried.remote_address(),
            client.local_addr().expect("client address")
        );
        let pending = preauth::PendingHandshakes::new(1);
        let slot = pending
            .acquire(retried.remote_address())
            .expect("pending TLS slot");
        let server_connecting = retried.accept().expect("accept validated connection");
        let (server_connection, client_connection) = timeout(Duration::from_secs(10), async {
            let (server_result, client_result) = tokio::join!(server_connecting, client_task);
            (
                server_result.expect("server QUIC handshake"),
                client_result
                    .expect("client task")
                    .expect("client QUIC handshake"),
            )
        })
        .await
        .expect("validated QUIC handshake timed out");
        assert!(slot.matches(server_connection.remote_address()));
        assert!(
            pending
                .acquire(server_connection.remote_address())
                .is_none()
        );
        preauth::check_transport(&server_connection, "relay.test").expect("bound SNI and ALPN");
        assert!(preauth::check_transport(&server_connection, "other.test").is_err());

        // Deliberately leave both maximum-size frames unread at the server.
        // QUIC flow control must block further bytes and parallel streams.
        timeout(Duration::from_secs(10), async {
            let (mut send, _recv) = client_connection.open_bi().await.unwrap();
            let frame = vec![0x51; MAX_HANDSHAKE_FRAME_LEN];
            for _ in 0..2 {
                RelayRuntime::write_handshake_frame(&mut send, &frame).await.unwrap();
            }
            tokio::select! {
                biased;
                result = client_connection.open_bi() => panic!("pre-auth second stream: {result:?}"),
                result = client_connection.open_uni() => panic!("pre-auth unidirectional stream: {result:?}"),
                result = send.write(&[1]) => panic!("excess pre-auth receive credit: {result:?}"),
                () = std::future::ready(()) => {}
            }
            // Exercise only the credit transition here. No application
            // authentication is asserted by this transport-level fixture.
            drop(slot);
            preauth::grant_application_credit(&server_connection);
            let mut uni = client_connection.open_uni().await.unwrap();
            uni.write_all(&[1]).await.unwrap();
            let (_new_send, _new_recv) = client_connection.open_bi().await.unwrap();
            let (_response, mut input) = server_connection.accept_bi().await.unwrap();
            for _ in 0..2 {
                let received = RelayRuntime::read_handshake_frame(&mut input).await.unwrap();
                assert_eq!(received.as_ref(), frame.as_slice());
            }
            // A truncated credential must fail without exposing partial bytes.
            send.write_all(&[0, 4, 0xff]).await.unwrap();
            send.finish().unwrap();
            assert!(matches!(
                RelayRuntime::read_handshake_frame(&mut input).await,
                Err(HandshakeError::Read(_))
            ));
        })
        .await
        .expect("staged QUIC stream credit");
        server_connection.close(0u32.into(), b"test complete");
        client_connection.close(0u32.into(), b"test complete");
    }
    #[tokio::test]
    async fn validated_nat_quota_refuses_the_second_quic_attempt_before_tls() {
        let fixture = CertificateTestFixture::new();
        let mut cfg = load_config(&format!(
            r#"{{"mode":"Entry","listen":"127.0.0.1:0","handshake":{}}}"#,
            fixture.handshake_config_json(fixture.manifest_file.path())
        ));
        cfg.config.pow.as_mut().unwrap().quotas.per_remote_burst = 1;
        let runtime = RelayRuntime::new_for_test(cfg.config).expect("relay fixture");
        let context = runtime.circuit_context();
        let pending = preauth::PendingHandshakes::new(1);
        let (server, client, first_server, first_client) = strict_test_quic_pair().await;
        let first = first_server.remote_address();
        let other_port = SocketAddr::new(first.ip(), first.port().wrapping_add(1));
        let attempt = RelayRuntime::begin_validated_handshake(&context, other_port)
            .expect("first attempt from this NAT");
        context.dos.record_failure(&attempt, Duration::ZERO);

        timeout(Duration::from_secs(10), async {
            let dial = client
                .connect(server.local_addr().unwrap(), "relay.test")
                .unwrap();
            let accept = async {
                let validated = validated_attempt(&server).await;
                let slot = pending.acquire(validated.remote_address()).unwrap();
                assert!(slot.matches(other_port));
                let circuits = shutdown::Circuits::new();
                RelayRuntime::handle_incoming(validated, context, slot, circuits.signal()).await;
            };
            let (result, ()) = tokio::join!(dial, accept);
            assert!(result.is_err(), "a throttled attempt must not complete TLS");
        })
        .await
        .expect("refused pre-auth connection");
        assert_eq!(runtime.metrics.snapshot().throttled_remote_quota, 1);
        assert!(pending.acquire(first).is_some());
        drop((first_server, first_client));
        client.close(0u32.into(), b"test complete");
        server.close(0u32.into(), b"test complete");
        tokio::join!(client.wait_idle(), server.wait_idle());
    }

    #[tokio::test]
    async fn finished_quic_stream_delivers_final_protected_vpn_record() {
        let dialer = Endpoint::client(SocketAddr::from(([127, 0, 0, 1], 0)))
            .expect("bind QUIC client endpoint");
        let transport = Arc::new(TransportConfig::default());
        let (server, client, server_connection, client_connection) =
            test_quic_pair(dialer, false, transport).await;

        let sender = async {
            let (mut send, _recv) = client_connection.open_bi().await.expect("open stream");
            let context = record_stream_context(send.id());
            let record = RecordLayer::new(SessionKey::new(vec![0xB6; 32]), RecordEndpoint::Client)
                .expect("client record layer")
                .stream(context)
                .expect("client record stream");
            let overlay = VpnOverlay::from_config(VpnConfig::default());
            let cell = overlay
                .data_cell(
                    [0xB6; 16],
                    VpnFlowLabelV1::for_session(&[0xB6; 16]),
                    0,
                    0,
                    VpnCellFlagsV1::new(false, false, false, false),
                    b"final protected packet".to_vec(),
                )
                .expect("vpn cell");
            let frame = overlay.pad_cell(cell).expect("vpn frame");
            let mut protected = RecordWriter::new(&mut send, record.sealer);
            crate::vpn::write_frame(&mut protected, &frame)
                .await
                .expect("write final frame");
            protected.shutdown().await.expect("finish protected stream");
            drop(protected);
            timeout(
                Duration::from_secs(2),
                wait_for_finished_quic_send_stream(&send),
            )
            .await
            .expect("peer acknowledgement timed out")
            .expect("peer acknowledged final stream bytes");
        };
        let receiver = async {
            let (_send, recv) = server_connection.accept_bi().await.expect("accept stream");
            let context = record_stream_context(recv.id());
            let record = RecordLayer::new(SessionKey::new(vec![0xB6; 32]), RecordEndpoint::Relay)
                .expect("relay record layer")
                .stream(context)
                .expect("relay record stream");
            let overlay = VpnOverlay::from_config(VpnConfig::default());
            let mut protected = RecordReader::new(recv, record.opener);
            let cell = crate::vpn::read_frame(&overlay, &mut protected)
                .await
                .expect("read final frame");
            let mut trailing = Vec::new();
            protected
                .read_to_end(&mut trailing)
                .await
                .expect("read finished stream");
            assert!(trailing.is_empty());
            cell
        };
        let ((), cell) = tokio::join!(sender, receiver);
        assert_eq!(cell.payload, b"final protected packet");
        server_connection.close(0u32.into(), b"test complete");
        client_connection.close(0u32.into(), b"test complete");
        server.close(0u32.into(), b"test complete");
        client.close(0u32.into(), b"test complete");
        tokio::join!(server.wait_idle(), client.wait_idle());
    }
    #[test]
    fn relay_quic_server_rejects_tls_early_data() {
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["relay.test".to_owned()])
                .expect("generate test certificate");
        let key =
            PrivateKeyDer::try_from(signing_key.serialize_der()).expect("encode test private key");
        let tls = RelayRuntime::tls_server_config(vec![cert.der().clone()], key)
            .expect("build relay TLS configuration");
        assert_eq!(tls.max_early_data_size, 0);
        assert_eq!(tls.send_tls13_tickets, 0);
        assert_eq!(tls.alpn_protocols, vec![SORANET_QUIC_ALPN.to_vec()]);
    }
    #[test]
    fn relay_tls_file_loaders_enforce_first_release_bounds() {
        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["relay.test".to_owned()])
                .expect("generate test certificate");
        let directory = secure_test_tempdir();
        let certificate_path = directory.path().join("relay-chain.pem");
        let private_key_path = directory.path().join("relay-key.pem");
        let certificate_pem = format!("{}\n", cert.pem());
        std::fs::write(
            &certificate_path,
            certificate_pem.repeat(TLS_CERTIFICATE_CHAIN_MAX_ENTRIES_V1),
        )
        .expect("write exact certificate chain");
        let certificates = RelayRuntime::load_certificates(&certificate_path)
            .expect("exact certificate chain must load");
        assert_eq!(certificates.len(), TLS_CERTIFICATE_CHAIN_MAX_ENTRIES_V1);
        std::fs::write(
            &certificate_path,
            certificate_pem.repeat(TLS_CERTIFICATE_CHAIN_MAX_ENTRIES_V1 + 1),
        )
        .expect("write oversized certificate chain");
        let error = RelayRuntime::load_certificates(&certificate_path)
            .expect_err("max+1 certificates must fail");
        assert!(error.to_string().contains("certificate limit"), "{error}");
        #[cfg(windows)]
        drop(
            iroha_fs::RetainedFile::create_new_private(&private_key_path)
                .expect("private key file"),
        );
        std::fs::write(&private_key_path, signing_key.serialize_pem()).expect("write private key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&private_key_path, std::fs::Permissions::from_mode(0o600))
                .expect("protect private key");
        }
        RelayRuntime::load_private_key(&private_key_path).expect("valid private key must load");
        std::fs::write(
            &private_key_path,
            vec![0_u8; TLS_PRIVATE_KEY_MAX_BYTES_V1 + 1],
        )
        .expect("write oversized private key");
        let error = RelayRuntime::load_private_key(&private_key_path)
            .expect_err("max+1 private key must fail before parse");
        assert!(error.to_string().contains("first-release limit"), "{error}");
    }
    #[test]
    fn production_transport_requires_tls_bundle_directory_and_exact_leaf_pin() {
        let missing_tls = load_config(r#"{"mode":"Entry","listen":"127.0.0.1:0"}"#);
        let error = RelayRuntime::prepare_server_transport(&missing_tls.config, None, None, false)
            .expect_err("production transport must not synthesize a self-signed leaf");
        assert!(error.to_string().contains("tls.certificate_path"));

        let rcgen::CertifiedKey { cert, signing_key } =
            rcgen::generate_simple_self_signed(vec!["relay.test".to_owned()])
                .expect("generate pinned test certificate");
        let leaf_spki =
            leaf_certificate_spki_sha256(cert.der().as_ref()).expect("extract test leaf SPKI");
        let directory = secure_test_tempdir();
        let certificate_path = directory.path().join("relay-chain.pem");
        let private_key_path = directory.path().join("relay-key.pem");
        std::fs::write(&certificate_path, cert.pem()).expect("write certificate");
        #[cfg(windows)]
        drop(
            iroha_fs::RetainedFile::create_new_private(&private_key_path)
                .expect("private key file"),
        );
        std::fs::write(&private_key_path, signing_key.serialize_pem()).expect("write private key");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&private_key_path, std::fs::Permissions::from_mode(0o600))
                .expect("protect private key");
        }
        let config = load_config(&format!(
            r#"{{
                "mode": "Entry",
                "listen": "127.0.0.1:0",
                "tls": {{
                    "certificate_path": {},
                    "private_key_path": {}
                }},
                "guard_directory": {{
                    "snapshot_path": {},
                    "expected_snapshot_digest_hex": "{}"
                }}
            }}"#,
            fixture_path_json(&certificate_path),
            fixture_path_json(&private_key_path),
            fixture_path_json(&directory.path().join("directory.norito")),
            "11".repeat(32),
        ));
        let matching = CertificateTestFixture::with_spki(leaf_spki);
        let (_, trust) = RelayRuntime::prepare_server_transport(
            &config.config,
            Some(&matching.bundle),
            Some(2_000_000_000),
            false,
        )
        .expect("exact signed leaf pin and directory trust");
        assert_eq!(
            trust
                .expect("authenticated transport trust")
                .tls_spki_sha256,
            leaf_spki
        );

        let missing_bundle = RelayRuntime::prepare_server_transport(
            &config.config,
            None,
            Some(2_000_000_000),
            false,
        )
        .expect_err("TLS files without an authenticated relay certificate must fail");
        assert!(
            missing_bundle
                .to_string()
                .contains("authenticated relay certificate")
        );
        let mismatched = CertificateTestFixture::new();
        let mismatch = RelayRuntime::prepare_server_transport(
            &config.config,
            Some(&mismatched.bundle),
            Some(2_000_000_000),
            false,
        )
        .expect_err("leaf key substitution must fail for non-VPN relays too");
        assert!(
            mismatch
                .to_string()
                .contains("selected signed relay endpoint pin")
        );
        let missing_directory = RelayRuntime::prepare_server_transport(
            &config.config,
            Some(&matching.bundle),
            None,
            false,
        )
        .expect_err("authenticated directory validity is mandatory");
        assert!(missing_directory.to_string().contains("directory validity"));
    }
    #[cfg(unix)]
    #[test]
    fn relay_tls_private_key_requires_private_direct_file() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let rcgen::CertifiedKey { signing_key, .. } =
            rcgen::generate_simple_self_signed(vec!["relay.test".to_owned()])
                .expect("generate test certificate");
        let directory = secure_test_tempdir();
        let private_key_path = directory.path().join("relay-key.pem");
        let link_path = directory.path().join("relay-key.link");
        std::fs::write(&private_key_path, signing_key.serialize_pem()).expect("write private key");
        std::fs::set_permissions(&private_key_path, std::fs::Permissions::from_mode(0o644))
            .expect("set unsafe private-key permissions");
        let error = RelayRuntime::load_private_key(&private_key_path)
            .expect_err("world-readable private key must fail closed");
        assert!(error.to_string().contains("group or other"), "{error}");

        std::fs::set_permissions(&private_key_path, std::fs::Permissions::from_mode(0o600))
            .expect("protect private key");
        symlink(&private_key_path, &link_path).expect("create private-key symlink");
        let error = RelayRuntime::load_private_key(&link_path)
            .expect_err("private-key symlink must fail closed");
        assert!(error.to_string().contains("regular file"), "{error}");
    }
    #[test]
    fn authenticated_transport_trust_expires_before_handshake_admission() {
        let trust = RelayTransportTrust {
            quic_multiaddr: "/dns/relay.test/udp/443/quic".to_owned(),
            tls_server_name: "relay.test".to_owned(),
            relay_mldsa65_public_key: [0x23; VPN_RELAY_MLDSA65_PUBLIC_KEY_BYTES_V1],
            tls_spki_sha256: [0x33; 32],
            relay_certificate_sha256: [0x44; 32],
            directory_snapshot_digest: [0x55; 32],
            valid_until_ms: 100,
        };
        ensure_transport_trust_current(Some(&trust), 99)
            .expect("trust is valid strictly before its authenticated boundary");
        assert!(matches!(
            ensure_transport_trust_current(Some(&trust), 100),
            Err(HandshakeError::TransportTrustExpired)
        ));
        assert!(matches!(
            ensure_transport_trust_current(Some(&trust), 101),
            Err(HandshakeError::TransportTrustExpired)
        ));
        ensure_transport_trust_current(None, u64::MAX)
            .expect("the crate-private self-signed test constructor has no production trust");
    }
    #[test]
    fn runtime_rejects_missing_private_manifest() {
        let fixture = CertificateTestFixture::new();
        let json = format!(
            r#"{{
                "mode": "Entry",
                "listen": "127.0.0.1:0",
                "handshake": {{
                    "certificate": {}
                }}
            }}"#,
            fixture.certificate_config_json(),
        );
        let config = load_config(&json);
        match RelayRuntime::new_for_test(config.config) {
            Err(RelayError::Config(ConfigError::Handshake(message))) => {
                assert!(message.contains("handshake.descriptor_manifest_path"));
            }
            Err(other) => panic!("expected missing-manifest config error, got {other}"),
            Ok(_) => panic!("runtime must fail closed without a private descriptor manifest"),
        }
    }
    #[test]
    fn runtime_loads_descriptor_commit_from_certificate() {
        let fixture = CertificateTestFixture::new();
        let json = format!(
            r#"{{
                "mode": "Entry",
                "listen": "127.0.0.1:0",
                "handshake": {{
                    "descriptor_manifest_path": {manifest},
                    "certificate": {{
                        "bundle_path": {bundle},
                        "issuer_ed25519_hex": "{issuer_ed}",
                        "issuer_mldsa_hex": "{issuer_mldsa}"
                    }}
                }}
            }}"#,
            manifest = fixture_path_json(fixture.manifest_file.path()),
            bundle = fixture_path_json(fixture.bundle_file.path()),
            issuer_ed = fixture.issuer_ed25519_hex,
            issuer_mldsa = fixture.issuer_mldsa_hex,
        );
        let config = load_config(&json);
        let runtime = RelayRuntime::new_for_test(config.config).expect("runtime");
        assert_eq!(runtime.descriptor_commit(), fixture.descriptor_commit);
        let stored_bundle = runtime.certificate_bundle();
        assert_eq!(
            stored_bundle.certificate.descriptor_commit,
            fixture.descriptor_commit
        );
    }
    #[test]
    fn runtime_rejects_expired_certificate_at_startup() {
        let fixture = CertificateTestFixture::with_valid_until(2);
        let json = format!(
            r#"{{
                "mode": "Entry",
                "listen": "127.0.0.1:0",
                "handshake": {{
                    "descriptor_manifest_path": {manifest},
                    "certificate": {{
                        "bundle_path": {bundle},
                        "issuer_ed25519_hex": "{issuer_ed}",
                        "issuer_mldsa_hex": "{issuer_mldsa}"
                    }}
                }}
            }}"#,
            manifest = fixture_path_json(fixture.manifest_file.path()),
            bundle = fixture_path_json(fixture.bundle_file.path()),
            issuer_ed = fixture.issuer_ed25519_hex,
            issuer_mldsa = fixture.issuer_mldsa_hex,
        );
        let config = load_config(&json);
        let err = match RelayRuntime::new_for_test(config.config) {
            Ok(_) => panic!("expired certificate must fail at startup"),
            Err(err) => err,
        };
        assert!(
            err.to_string().contains("expired"),
            "unexpected startup error: {err}"
        );
    }
    #[test]
    fn runtime_rejects_descriptor_commit_mismatch() {
        let fixture = CertificateTestFixture::new();
        let mismatch_hex = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
        let json = format!(
            r#"{{
                "mode": "Entry",
                "listen": "127.0.0.1:0",
                "handshake": {{
                    "descriptor_manifest_path": {manifest},
                    "descriptor_commit_hex": "{mismatch}",
                    "certificate": {{
                        "bundle_path": {bundle},
                        "issuer_ed25519_hex": "{issuer_ed}",
                        "issuer_mldsa_hex": "{issuer_mldsa}"
                    }}
                }}
            }}"#,
            manifest = fixture_path_json(fixture.manifest_file.path()),
            bundle = fixture_path_json(fixture.bundle_file.path()),
            issuer_ed = fixture.issuer_ed25519_hex,
            issuer_mldsa = fixture.issuer_mldsa_hex,
            mismatch = mismatch_hex,
        );
        let config = load_config(&json);
        match RelayRuntime::new_for_test(config.config) {
            Err(RelayError::Config(ConfigError::Handshake(message))) => {
                assert!(
                    message.contains("descriptor_commit_hex"),
                    "unexpected error message: {message}"
                );
            }
            Err(other) => panic!("expected handshake config error, got {other:?}"),
            Ok(_) => panic!("expected mismatch to error"),
        }
    }
    #[test]
    fn runtime_config_requires_mldsa65_issuer_key() {
        let fixture = CertificateTestFixture::new();
        let json = format!(
            r#"{{
                "mode": "Entry",
                "listen": "127.0.0.1:0",
                "handshake": {{
                    "descriptor_manifest_path": {manifest},
                    "certificate": {{
                        "bundle_path": {bundle},
                        "issuer_ed25519_hex": "{issuer_ed}"
                    }}
                }}
            }}"#,
            manifest = fixture_path_json(fixture.manifest_file.path()),
            bundle = fixture_path_json(fixture.bundle_file.path()),
            issuer_ed = fixture.issuer_ed25519_hex,
        );
        let file = secure_test_tempfile();
        std::fs::write(file.path(), json).expect("write temp config");
        match RelayConfig::load(file.path()) {
            Err(ConfigError::Handshake(message)) => {
                assert!(
                    message.contains("issuer_mldsa_hex"),
                    "unexpected error message: {message}"
                );
            }
            Err(other) => panic!("expected handshake config error, got {other:?}"),
            Ok(_) => panic!("missing ML-DSA issuer key must fail config validation"),
        }
    }
    fn negotiated_caps_fixture() -> NegotiatedCapabilities {
        NegotiatedCapabilities {
            kem: KemAdvertisement {
                id: KemId::MlKem768,
                required: true,
            },
            signatures: vec![SignatureAdvertisement {
                id: SignatureId::Dilithium3,
                required: true,
            }],
            padding: 1024,
            descriptor_commit: None,
            grease: Vec::new(),
            constant_rate: None,
        }
    }
    #[test]
    fn validate_client_selection_rejects_kem_mismatch() {
        let negotiated = negotiated_caps_fixture();
        let err = validate_client_selection(
            &negotiated,
            KemId::MlKem1024.code(),
            SignatureId::Dilithium3.code(),
        )
        .expect_err("kem mismatch should fail");
        match err {
            HandshakeError::InvalidClient(field) => {
                assert_eq!(field, "client kem_id does not match negotiated capability");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
    #[test]
    fn validate_client_selection_rejects_unsupported_signature_id() {
        let negotiated = negotiated_caps_fixture();
        let err = validate_client_selection(&negotiated, KemId::MlKem768.code(), 0x02)
            .expect_err("unsupported signature identifier should fail");
        match err {
            HandshakeError::InvalidClient(field) => {
                assert_eq!(field, "client sig_id is not a supported signature suite");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
    #[test]
    fn validate_client_selection_accepts_matching_ids() {
        let negotiated = negotiated_caps_fixture();
        validate_client_selection(
            &negotiated,
            KemId::MlKem768.code(),
            SignatureId::Dilithium3.code(),
        )
        .expect("matching ids accepted");
    }
    #[test]
    fn append_grease_tlvs_preserves_order() {
        let base = vec![0xAA, 0xBB];
        let grease = vec![
            GreaseEntry {
                ty: 0x7f10,
                value: vec![0x01],
            },
            GreaseEntry {
                ty: 0x7f11,
                value: vec![0x02, 0x03],
            },
        ];
        let appended = append_grease_tlvs(base.clone(), &grease).expect("append grease");
        let expected = [
            0xAA, 0xBB, 0x7f, 0x10, 0x00, 0x01, 0x01, 0x7f, 0x11, 0x00, 0x02, 0x02, 0x03,
        ];
        assert_eq!(appended, expected);
    }
    #[test]
    fn append_grease_tlvs_rejects_oversized_values_without_truncation() {
        let err = append_grease_tlvs(
            Vec::new(),
            &[GreaseEntry {
                ty: 0x7F20,
                value: vec![0xAB; usize::from(u16::MAX) + 1],
            }],
        )
        .expect_err("oversized GREASE TLV must fail");
        assert!(matches!(
            err,
            CapabilityError::CapabilityValueTooLarge {
                ty: 0x7F20,
                length
            } if length == usize::from(u16::MAX) + 1
        ));
    }
    #[test]
    fn append_grease_tlvs_rejects_oversized_aggregate_before_growth() {
        let err = append_grease_tlvs(vec![0xAA; capability::MAX_CAP_VECTOR_LEN + 1], &[])
            .expect_err("oversized base vector must fail before appending");
        assert!(matches!(err, CapabilityError::CapabilityVectorTooLarge));

        let base = vec![0xAA; capability::MAX_CAP_VECTOR_LEN - 4];
        let err = append_grease_tlvs(
            base,
            &[GreaseEntry {
                ty: 0x7F21,
                value: vec![0xBB],
            }],
        )
        .expect_err("aggregate GREASE vector must stay within the parser ceiling");
        assert!(matches!(err, CapabilityError::CapabilityVectorTooLarge));
    }
    #[test]
    fn runtime_honours_exact_private_manifest_and_certificate_identities() {
        let seed_hex = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        let seed: [u8; 32] = hex::decode(seed_hex)
            .expect("valid fixture seed")
            .try_into()
            .expect("fixture seed has exact Ed25519 width");
        let fixture = CertificateTestFixture::with_identity_seed(seed);
        let json = format!(
            r#"{{
                "mode": "Entry",
                "listen": "127.0.0.1:0",
                "handshake": {}
            }}"#,
            fixture.handshake_config_json(fixture.manifest_file.path()),
        );
        let config = load_config(&json);
        let runtime = RelayRuntime::new_for_test(config.config).expect("runtime");
        let context = runtime.circuit_context();
        let expected_private =
            PrivateKey::from_bytes(Algorithm::Ed25519, &seed).expect("configured key parse");
        let expected_pair =
            KeyPair::from_private_key(expected_private).expect("configured keypair derive");
        assert_eq!(
            context.relay_authentication_signer.ed25519_public_key(),
            expected_pair.public_key()
        );
        let (_, signer_mldsa65) = context
            .relay_authentication_signer
            .mldsa65_public_key()
            .try_to_bytes()
            .expect("fixture ML-DSA-65 public key");
        assert_eq!(
            signer_mldsa65,
            fixture.bundle.certificate.identity_mldsa65.as_slice()
        );
        let expected_binding: [u8; 32] = Sha256::digest(
            fixture
                .bundle
                .try_to_cbor()
                .expect("canonical fixture bundle"),
        )
        .into();
        assert_eq!(
            context
                .relay_authentication_signer
                .authenticated_binding_digest(),
            &expected_binding
        );
    }
    #[test]
    fn runtime_uses_mandatory_pow_policy() {
        let dir = secure_test_tempdir();
        let replay_path = dir.path().join("ticket-replays.norito");
        let fixture = CertificateTestFixture::new();
        let json = format!(
            r#"{{
                "mode": "Entry",
                "listen": "127.0.0.1:0",
                "handshake": {},
                "pow": {{
                    "difficulty": 6,
                    "max_future_skew_secs": 120,
                    "min_ticket_ttl_secs": 10,
                    "revocation_store_path": {}
                }}
            }}"#,
            fixture.handshake_config_json(fixture.manifest_file.path()),
            fixture_path_json(&replay_path)
        );
        let config = load_config(&json);
        let runtime = RelayRuntime::new_for_test(config.config).expect("runtime");
        let context = runtime.circuit_context();
        assert_eq!(context.dos.current_puzzle_parameters().difficulty(), 6);
        let replay_state = context.ticket_replays.lock().expect("ticket replay lock");
        assert_eq!(
            replay_state.capacity,
            pow::TICKET_REVOCATION_STORE_MAX_ENTRIES_V1
        );
    }
    #[cfg(unix)]
    #[test]
    fn runtime_fails_closed_on_corrupt_ticket_replay_snapshot() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = secure_test_tempdir();
        let replay_path = dir.path().join("ticket-replays.norito");
        std::fs::write(&replay_path, b"corrupt replay snapshot").expect("write corrupt snapshot");
        std::fs::set_permissions(&replay_path, std::fs::Permissions::from_mode(0o600))
            .expect("make corrupt replay snapshot owner-private");
        let fixture = CertificateTestFixture::new();
        let json = format!(
            r#"{{
                "mode": "Entry",
                "listen": "127.0.0.1:0",
                "handshake": {},
                "pow": {{
                    "difficulty": 6,
                    "max_future_skew_secs": 120,
                    "min_ticket_ttl_secs": 10,
                    "revocation_store_path": {}
                }}
            }}"#,
            fixture.handshake_config_json(fixture.manifest_file.path()),
            fixture_path_json(&replay_path)
        );
        let config = load_config(&json);
        match RelayRuntime::new_for_test(config.config) {
            Err(RelayError::Config(ConfigError::TicketReplayStore(message))) => {
                assert!(
                    message.contains("parse"),
                    "unexpected replay-store error: {message}"
                );
            }
            Err(other) => panic!("expected ticket replay-store error, got {other:?}"),
            Ok(_) => panic!("corrupt ticket replay state must fail startup"),
        }
    }
    #[test]
    fn a_replay_store_from_a_clock_that_was_ahead_stops_the_start() {
        let directory = TempDir::new().expect("directory");
        let mut pow = config::PowConfig {
            revocation_store_path: directory.path().join("replays.norito"),
            ..config::PowConfig::default()
        };
        pow.apply_defaults().expect("defaults");
        let now = SystemTime::now();
        let work_with_a_lead_of = |seconds| {
            let then = now + Duration::from_secs(seconds);
            let mut state = TicketReplayState::load(&pow, then).expect("a clock ahead");
            state
                .persisted
                .purge_expired(then)
                .expect("work at that time");
        };
        work_with_a_lead_of(20);
        drop(TicketReplayState::load(&pow, now).expect("an ordinary correction"));
        drop(TicketReplayState::load(&pow, now + Duration::from_secs(86_400)).expect("a start"));
        drop(TicketReplayState::load(&pow, now).expect("a start alone spends no ticket"));
        work_with_a_lead_of(86_400);
        match TicketReplayState::load(&pow, now) {
            Err(ConfigError::TicketReplayStore(message)) => {
                assert!(message.contains("After a wrong clock"), "{message}");
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
    #[test]
    fn runtime_loads_identity_from_manifest() {
        let seed_hex = "c1d1c2f493ad2db3fbc5ff0bfb8bb4e0f2c5c2d9e9caa8ffd5d38a1808fa4c55";
        let seed: [u8; 32] = hex::decode(seed_hex)
            .expect("valid fixture seed")
            .try_into()
            .expect("fixture seed has exact Ed25519 width");
        let fixture = CertificateTestFixture::with_identity_seed(seed);
        let json = format!(
            r#"{{
                "mode": "Entry",
                "listen": "127.0.0.1:0",
                "handshake": {}
            }}"#,
            fixture.handshake_config_json(fixture.manifest_file.path()),
        );
        let config = load_config(&json);
        let runtime = RelayRuntime::new_for_test(config.config).expect("runtime");
        let context = runtime.circuit_context();
        let expected_private =
            PrivateKey::from_bytes(Algorithm::Ed25519, &seed).expect("manifest key parse");
        let expected_pair =
            KeyPair::from_private_key(expected_private).expect("manifest keypair derive");
        assert_eq!(
            context.relay_authentication_signer.ed25519_public_key(),
            expected_pair.public_key()
        );
    }
    #[test]
    fn runtime_fails_when_manifest_missing_key() {
        let fixture = CertificateTestFixture::new();
        std::fs::write(
            fixture.manifest_file.path(),
            format!(
                r#"{{
                    "version": 1,
                    "identity": {{
                        "ed25519_private_key_hex": "{}"
                    }}
                }}"#,
                hex::encode(fixture.identity_seed),
            ),
        )
        .expect("write manifest");
        let json = format!(
            r#"{{
                "mode": "Entry",
                "listen": "127.0.0.1:0",
                "handshake": {}
            }}"#,
            fixture.handshake_config_json(fixture.manifest_file.path()),
        );
        let config = load_config(&json);
        match RelayRuntime::new_for_test(config.config) {
            Err(RelayError::Config(ConfigError::DescriptorManifest { message, .. })) => {
                assert!(
                    message.contains("missing"),
                    "unexpected manifest error message: {message}"
                );
            }
            Err(other) => panic!("expected manifest error, got {other:?}"),
            Ok(_) => panic!("expected manifest error, got Ok(_)"),
        }
    }
    #[test]
    fn incentive_metrics_expose_relay_label() {
        let summary = EpochSummary {
            epoch: 3,
            uptime_seconds: 90,
            scheduled_uptime_seconds: 120,
            verified_bandwidth_bytes: 2_048,
            confidence_floor_per_mille: 875,
            measurement_ids: vec![[0x99; 32]],
            unwritten_snapshots: 1,
            snapshot_failures: 3,
        };
        let metrics = render_incentive_prometheus(TEST_RELAY_ID, &[summary], RelayMode::Entry)
            .expect("bounded incentive metrics");
        let relay_hex = hex::encode(TEST_RELAY_ID);
        assert!(
            metrics.contains(&format!("relay=\"{relay_hex}\"")),
            "metrics should include relay label: {metrics}"
        );
        assert!(
            metrics.contains("soranet_relay_bandwidth_verified_bytes_total"),
            "bandwidth metric missing: {metrics}"
        );
        for (name, value) in [
            ("soranet_relay_incentive_snapshots_unwritten", 1),
            ("soranet_relay_incentive_snapshot_failures_total", 3),
        ] {
            let labels = format!("{{mode=\"entry\",relay=\"{relay_hex}\",epoch=\"3\"}}");
            let sample = format!("\n{name}{labels} {value}\n");
            assert!(metrics.contains(&sample), "{sample} missing: {metrics}");
        }
    }
    #[test]
    fn incentive_metrics_reject_epoch_count_max_plus_one() {
        let summary = EpochSummary {
            epoch: 3,
            uptime_seconds: u64::MAX,
            scheduled_uptime_seconds: u64::MAX,
            verified_bandwidth_bytes: u128::MAX,
            confidence_floor_per_mille: 1_000,
            measurement_ids: Vec::new(),
            unwritten_snapshots: usize::MAX,
            snapshot_failures: u64::MAX,
        };
        let exact = vec![summary.clone(); INCENTIVE_MAX_ACTIVE_EPOCHS_V1];
        render_incentive_prometheus(TEST_RELAY_ID, &exact, RelayMode::Entry)
            .expect("exact epoch corridor");
        let overflow = vec![summary; INCENTIVE_MAX_ACTIVE_EPOCHS_V1 + 1];
        assert!(render_incentive_prometheus(TEST_RELAY_ID, &overflow, RelayMode::Entry).is_err());
    }
    #[test]
    fn admin_authorization_verifies_the_complete_bearer_token() {
        let file = secure_test_tempfile();
        std::fs::write(file.path(), b"soranet-admin-token-0123456789abcdef\n")
            .expect("write admin token");
        let authorization =
            AdminAuthorization::load(file.path()).expect("load protected admin token");
        let rendered = format!("{authorization:?}");
        assert!(rendered.contains("<redacted>"));
        assert!(!rendered.contains(&authorization.token_hash.to_hex().to_string()));
        assert!(authorization.matches("soranet-admin-token-0123456789abcdef"));
        assert!(!authorization.matches("soranet-admin-token-0123456789abcdeg"));
        assert!(!authorization.matches("soranet-admin-token-0123456789abcde"));
    }
    #[test]
    fn admin_authorization_rejects_placeholder_secret() {
        let file = secure_test_tempfile();
        std::fs::write(file.path(), b"REPLACE_ME").expect("write placeholder token");
        let err = AdminAuthorization::load(file.path()).expect_err("short token must fail closed");
        assert!(matches!(err, ConfigError::Admin(message) if message.contains("32 to 256")));
    }
    #[cfg(unix)]
    #[test]
    fn admin_authorization_rejects_group_readable_secret() {
        use std::os::unix::fs::PermissionsExt as _;
        let file = secure_test_tempfile();
        std::fs::write(file.path(), b"soranet-admin-token-0123456789abcdef")
            .expect("write admin token");
        std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o640))
            .expect("set dedicated-group token permissions");
        let err = AdminAuthorization::load(file.path()).expect_err("group access must fail");
        assert!(matches!(err, ConfigError::Admin(message) if message.contains("group or other")));
    }
    #[cfg(unix)]
    #[test]
    fn admin_authorization_rejects_world_readable_secret() {
        use std::os::unix::fs::PermissionsExt as _;
        let file = secure_test_tempfile();
        std::fs::write(file.path(), b"soranet-admin-token-0123456789abcdef")
            .expect("write admin token");
        std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o644))
            .expect("set world-readable token permissions");
        let err = AdminAuthorization::load(file.path()).expect_err("broad permissions must fail");
        assert!(matches!(err, ConfigError::Admin(message) if message.contains("group or other")));
    }
    #[cfg(unix)]
    #[test]
    fn admin_authorization_rejects_symbolic_link() {
        use std::os::unix::fs::symlink;
        let directory = secure_test_tempdir();
        let target = directory.path().join("admin.token");
        let link = directory.path().join("admin.link");
        std::fs::write(&target, b"soranet-admin-token-0123456789abcdef")
            .expect("write admin token");
        symlink(&target, &link).expect("create admin token symlink");
        let err = AdminAuthorization::load(&link).expect_err("symlink must fail closed");
        assert!(matches!(err, ConfigError::Admin(message) if message.contains("regular file")));
    }
    #[tokio::test]
    async fn admin_request_reader_accepts_fragmented_headers() {
        let (mut writer, mut reader) = duplex(ADMIN_MAX_HEADER_BYTES_V1);
        let long_header = "a".repeat(2_048);
        let request = format!("GET /healthz HTTP/1.1\r\nX-Padding: {long_header}\r\n\r\n");
        writer
            .write_all(request.as_bytes())
            .await
            .expect("write fragmented request fixture");
        let parsed = RelayRuntime::read_admin_request(&mut reader, Duration::from_secs(1))
            .await
            .expect("bounded complete request");
        assert_eq!(parsed, request);
    }
    #[tokio::test]
    async fn admin_request_reader_rejects_oversized_incomplete_headers() {
        let (mut writer, mut reader) = duplex(ADMIN_MAX_HEADER_BYTES_V1);
        writer
            .write_all(&vec![b'a'; ADMIN_MAX_HEADER_BYTES_V1])
            .await
            .expect("write oversized request fixture");
        let error = RelayRuntime::read_admin_request(&mut reader, Duration::from_secs(1))
            .await
            .expect_err("oversized headers must fail closed");
        assert_eq!(error.kind(), ErrorKind::InvalidData);
    }
    #[tokio::test]
    async fn admin_request_reader_times_out_stalled_clients() {
        let (_writer, mut reader) = duplex(64);
        let error = RelayRuntime::read_admin_request(&mut reader, Duration::from_millis(10))
            .await
            .expect_err("stalled request must time out");
        assert_eq!(error.kind(), ErrorKind::TimedOut);
    }
    #[test]
    fn admin_auth_rejects_ambiguous_or_body_framed_headers() {
        const TOKEN: &str = "soranet-test-admin-token-00000001";
        let valid = format!(
            "GET /metrics HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"
        );
        assert_eq!(
            RelayRuntime::parse_admin_request(&valid).and_then(|request| request.bearer_token),
            Some(TOKEN)
        );
        for invalid in [
            format!("GET /metrics HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\n folded\r\n\r\n"),
            format!(
                "GET /metrics HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\nContent-Length: 0\r\n\r\n"
            ),
            format!(
                "GET /metrics HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\nTransfer-Encoding: chunked\r\n\r\n"
            ),
            format!(
                "GET /metrics HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"
            ),
            format!("GET /metrics HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\nMalformed\r\n\r\n"),
        ] {
            assert!(
                RelayRuntime::parse_admin_request(&invalid).is_none(),
                "ambiguous request was accepted: {invalid:?}"
            );
        }
    }
    #[test]
    fn admin_parser_rejects_request_line_and_host_smuggling_forms() {
        const TOKEN: &str = "soranet-test-admin-token-00000001";
        let http_10 = format!("GET /metrics HTTP/1.0\r\nAuthorization: Bearer {TOKEN}\r\n\r\n");
        assert_eq!(
            RelayRuntime::parse_admin_request(&http_10).and_then(|request| request.bearer_token),
            Some(TOKEN)
        );
        for invalid in [
            format!("GET /metrics HTTP/1.1\nHost: localhost\nAuthorization: Bearer {TOKEN}\n\n"),
            format!(
                "GET\t/metrics\tHTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"
            ),
            format!(
                "GET  /metrics HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"
            ),
            format!(
                "GET http://localhost/metrics HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"
            ),
            format!(
                "GET //localhost/metrics HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"
            ),
            format!("GET /metrics HTTP/1.1\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"),
            format!(
                "GET /metrics HTTP/1.1\r\nHost: localhost\r\nHost: proxy\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"
            ),
            format!("GET /metrics HTTP/1.1\r\nHost:\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"),
            format!(
                "GET /metrics HTTP/1.1\r\nHost: localhost\r\nAuthorization:  Bearer {TOKEN}\r\n\r\n"
            ),
            format!(
                "GET /metrics HTTP/1.1\r\nHost: localhost\r\nAuthorization:\tBearer {TOKEN}\r\n\r\n"
            ),
            format!(
                "GET /ignored HTTP/1.1\nGET /metrics HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"
            ),
        ] {
            assert!(
                RelayRuntime::parse_admin_request(&invalid).is_none(),
                "ambiguous request was accepted: {invalid:?}"
            );
        }
    }
    #[tokio::test]
    async fn admin_endpoint_suppresses_sparse_events_and_serves_proxy_alerts() {
        const ADMIN_TOKEN: &str = "soranet-test-admin-token-00000001";
        let metrics = Arc::new(Metrics::new());
        let privacy = Arc::new(PrivacyAggregator::new(PrivacyConfig::default()));
        let privacy_events = Arc::new(PrivacyEventBuffer::new(8));
        let proxy_policy_events = Arc::new(ProxyPolicyEventBuffer::new(8));
        let performance = Arc::new(Mutex::new(RelayPerformanceAccumulator::new(TEST_RELAY_ID)));
        let mode = RelayMode::Middle;
        let privacy_mode: SoranetPrivacyModeV1 = mode.into();
        let event_time = SystemTime::now();
        privacy_events.record_handshake_success(privacy_mode, event_time, Some(37), Some(5));
        privacy_events.record_throttle(
            privacy_mode,
            event_time,
            SoranetPrivacyThrottleScopeV1::RemoteQuota,
        );
        proxy_policy_events.record_downgrade(privacy_mode, event_time);
        let listener = match TcpListener::bind("127.0.0.1:0").await {
            Ok(listener) => listener,
            Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                eprintln!(
                    "skipping admin_endpoint_suppresses_sparse_events_and_serves_proxy_alerts: {error}"
                );
                return;
            }
            Err(error) => panic!("failed to bind test listener: {error}"),
        };
        let addr = listener
            .local_addr()
            .expect("retrieve listener addr for admin endpoint");
        let server = {
            let resources = AdminResources {
                metrics: Arc::clone(&metrics),
                privacy: Arc::clone(&privacy),
                privacy_events: Arc::clone(&privacy_events),
                proxy_policy_events: Arc::clone(&proxy_policy_events),
                performance: Arc::clone(&performance),
            };
            let authorization = Arc::new(AdminAuthorization {
                token_hash: blake3::hash(ADMIN_TOKEN.as_bytes()),
            });
            tokio::spawn(RelayRuntime::serve_admin(
                resources,
                TEST_RELAY_ID,
                listener,
                mode,
                authorization,
            ))
        };
        let mut unauthorized_stream = TcpStream::connect(addr)
            .await
            .expect("connect to protected admin endpoint");
        unauthorized_stream
            .write_all(
                b"GET /privacy/events HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
            )
            .await
            .expect("write unauthenticated HTTP request");
        let mut unauthorized_response = Vec::new();
        unauthorized_stream
            .read_to_end(&mut unauthorized_response)
            .await
            .expect("read unauthenticated HTTP response");
        let unauthorized_text =
            String::from_utf8(unauthorized_response).expect("response must be UTF-8");
        assert!(
            unauthorized_text.starts_with("HTTP/1.1 401 Unauthorized"),
            "expected authentication failure, got: {unauthorized_text}"
        );
        let mut health_stream = TcpStream::connect(addr)
            .await
            .expect("connect to protected health endpoint");
        health_stream
            .write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .expect("write unauthenticated health request");
        let mut health_response = Vec::new();
        health_stream
            .read_to_end(&mut health_response)
            .await
            .expect("read unauthenticated health response");
        let health_text = String::from_utf8(health_response).expect("response must be UTF-8");
        assert!(
            health_text.starts_with("HTTP/1.1 401 Unauthorized"),
            "health endpoint bypassed authentication: {health_text}"
        );
        let mut stream = TcpStream::connect(addr)
            .await
            .expect("connect to admin endpoint");
        stream
            .write_all(
                concat!(
                    "GET /privacy/events HTTP/1.1\r\n",
                    "Host: localhost\r\n",
                    "Authorization: Bearer soranet-test-admin-token-00000001\r\n",
                    "Connection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .expect("write HTTP request");
        let mut response = Vec::new();
        stream
            .read_to_end(&mut response)
            .await
            .expect("read HTTP response");
        let text = String::from_utf8(response).expect("response must be UTF-8");
        assert!(
            text.starts_with("HTTP/1.1 200 OK"),
            "expected 200 OK, got: {text}"
        );
        assert!(
            text.to_ascii_lowercase()
                .contains("content-type: application/x-ndjson"),
            "missing NDJSON content-type: {text}"
        );
        let body = text.split("\r\n\r\n").nth(1).unwrap_or_default();
        assert!(body.is_empty(), "a sparse cohort must stay private: {body}");
        stream.shutdown().await.expect("shutdown admin stream");
        let mut downgrade_stream = TcpStream::connect(addr)
            .await
            .expect("connect to proxy policy endpoint");
        downgrade_stream
            .write_all(
                concat!(
                    "GET /policy/proxy-toggle HTTP/1.1\r\n",
                    "Host: localhost\r\n",
                    "Authorization: Bearer soranet-test-admin-token-00000001\r\n",
                    "Connection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .expect("write downgrade HTTP request");
        let mut downgrade_response = Vec::new();
        downgrade_stream
            .read_to_end(&mut downgrade_response)
            .await
            .expect("read downgrade response");
        let downgrade_text =
            String::from_utf8(downgrade_response).expect("downgrade response must be UTF-8");
        assert!(
            downgrade_text.starts_with("HTTP/1.1 200 OK"),
            "expected downgrade endpoint to return 200 OK: {downgrade_text}"
        );
        assert!(
            downgrade_text
                .to_ascii_lowercase()
                .contains("content-type: application/x-ndjson"),
            "downgrade endpoint missing NDJSON content-type: {downgrade_text}"
        );
        assert!(
            downgrade_text.contains("\"reason\":\"downgrade\""),
            "downgrade payload missing downgrade event: {downgrade_text}"
        );
        assert!(
            !downgrade_text.contains("\"detail\""),
            "downgrade payload must not expose free-form detail: {downgrade_text}"
        );
        assert!(
            proxy_policy_events.drain_ndjson().is_empty(),
            "the endpoint serves an event only once"
        );
        downgrade_stream
            .shutdown()
            .await
            .expect("shutdown proxy policy stream");
        server.abort();
    }
    #[tokio::test]
    async fn privacy_events_endpoint_drains_buffer() {
        let metrics = Metrics::new();
        let privacy = PrivacyAggregator::new(PrivacyConfig::default());
        let privacy_events = PrivacyEventBuffer::new(32);
        let proxy_policy_events = ProxyPolicyEventBuffer::new(8);
        let performance = Mutex::new(RelayPerformanceAccumulator::new(TEST_RELAY_ID));
        let mode = RelayMode::Entry;
        let privacy_mode: SoranetPrivacyModeV1 = mode.into();
        let sample_time = SystemTime::now();
        for _ in 0..12 {
            privacy_events.record_handshake_success(privacy_mode, sample_time, Some(42), Some(7));
            privacy_events.record_throttle(
                privacy_mode,
                sample_time,
                SoranetPrivacyThrottleScopeV1::Congestion,
            );
        }
        let context = AdminRenderContext {
            metrics: &metrics,
            privacy: &privacy,
            privacy_events: &privacy_events,
            proxy_policy_events: &proxy_policy_events,
            performance: &performance,
        };
        let response =
            RelayRuntime::render_admin_response("/privacy/events", context, TEST_RELAY_ID, mode)
                .await;
        let parts: Vec<&str> = response.split("\r\n\r\n").collect();
        assert_eq!(parts.len(), 2, "expected HTTP header/body split");
        let headers = parts[0];
        let body = parts[1];
        assert!(
            headers.contains(NDJSON_CONTENT_TYPE),
            "response should advertize ndjson content-type: {headers}"
        );
        let minute = |when: SystemTime| {
            when.duration_since(UNIX_EPOCH)
                .expect("test time")
                .as_secs()
                / 60
        };
        if !body.is_empty() || minute(SystemTime::now()) == minute(sample_time) {
            assert_eq!(body.lines().count(), 24);
            assert!(body.contains("HandshakeSuccess") && body.contains("Throttle"));
            assert!(
                !body.contains("\"rtt_ms\":42") && !body.contains("\"active_circuits_after\":7")
            );
        }
        let expected_length = format!("content-length: {}", body.len());
        assert!(
            headers.to_ascii_lowercase().contains(&expected_length),
            "content-length header should match body size: {headers}"
        );
        let drained_context = AdminRenderContext {
            metrics: &metrics,
            privacy: &privacy,
            privacy_events: &privacy_events,
            proxy_policy_events: &proxy_policy_events,
            performance: &performance,
        };
        let drained = RelayRuntime::render_admin_response(
            "/privacy/events",
            drained_context,
            TEST_RELAY_ID,
            mode,
        )
        .await;
        let drained_parts: Vec<&str> = drained.split("\r\n\r\n").collect();
        assert_eq!(drained_parts.len(), 2, "expected HTTP header/body split");
        assert!(
            drained_parts[1].is_empty(),
            "privacy event buffer should be empty after drain"
        );
        assert!(
            drained_parts[0]
                .to_ascii_lowercase()
                .contains("content-length: 0"),
            "empty response should advertise zero content length"
        );
    }
    #[test]
    fn downgrade_events_hit_metrics_and_proxy_queue() {
        let metrics = Metrics::new();
        let proxy_policy_events = ProxyPolicyEventBuffer::new(4);
        let mode = RelayMode::Entry;
        let privacy_mode: SoranetPrivacyModeV1 = mode.into();
        let warnings = vec![CapabilityWarning {
            capability_type: 0x0101,
            message: "No overlapping handshake suite between client and relay".to_string(),
        }];
        let detail = downgrade_detail_from_warnings(&warnings).expect("detail slug");
        for warning in &warnings {
            metrics.record_downgrade(&warning.message);
        }
        let event_time = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        proxy_policy_events.record_downgrade(privacy_mode, event_time);
        let rendered = metrics.render_prometheus(mode, proxy_policy_events.queue_depth() as u64);
        let label_block =
            "mode=\"entry\",constant_rate_profile=\"unknown\",constant_rate_neighbors=\"0\"";
        assert!(
            rendered.contains(&format!(
                "sn16_handshake_downgrade_total{{{label_block},reason=\"{detail}\"}} 1"
            )),
            "downgrade counter missing or mislabeled: {rendered}"
        );
        assert!(
            rendered.contains(&format!(
                "soranet_proxy_policy_queue_depth{{{label_block}}} 1"
            )),
            "proxy queue depth gauge missing: {rendered}"
        );
        let ndjson = proxy_policy_events.drain_ndjson();
        assert!(
            ndjson.contains("\"reason\":\"downgrade\""),
            "proxy policy NDJSON must tag downgrade reason slug: {ndjson}"
        );
        assert!(
            !ndjson.contains("\"detail\""),
            "proxy policy NDJSON must not carry free-form detail: {ndjson}"
        );
    }

    #[test]
    fn production_relay_rejects_unqualified_quinn_dependency() {
        let error = validate_shipping_quinn_dependency()
            .expect_err("locked unqualified Quinn must remain fail-closed");
        let RelayError::Quic(reason) = error else {
            panic!("unexpected error: {error:?}");
        };
        assert!(reason.contains("locked quinn-proto"));
        assert!(reason.contains("transport requalification"));
        assert!(reason.contains("requalification"));
    }
}
