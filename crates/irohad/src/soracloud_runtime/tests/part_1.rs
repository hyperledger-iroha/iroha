//! Tests for the embedded Soracloud runtime manager.

use super::*;
use std::{
    fmt,
    net::TcpListener,
    num::NonZeroU64,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use eyre::Result;
use iroha_core::{kura::Kura, query::store::LiveQueryStore, state::World};
use iroha_crypto::{Algorithm, BlsNormal, KeyGenOption, KeyPair, PrivateKey, PublicKey, Signature};
use iroha_data_model::asset::AssetDefinitionId;
use iroha_data_model::{
    Level,
    block::BlockHeader,
    isi::Log,
    metadata::Metadata,
    smart_contract::manifest::EntryPointKind,
    soracloud::{
        AgentApartmentManifestV1, SECRET_ENVELOPE_VERSION_V1,
        SORA_AGENT_APARTMENT_RECORD_VERSION_V1, SORA_HF_PLACEMENT_RECORD_VERSION_V1,
        SORA_HF_SHARED_LEASE_MEMBER_VERSION_V1, SORA_HF_SHARED_LEASE_POOL_VERSION_V1,
        SORA_HF_SOURCE_RECORD_VERSION_V1, SORA_MODEL_HOST_CAPABILITY_RECORD_VERSION_V1,
        SORA_SERVICE_DEPLOYMENT_STATE_VERSION_V1, SORA_SERVICE_MAILBOX_MESSAGE_VERSION_V1,
        SORA_SERVICE_ROLLOUT_STATE_VERSION_V1, SORA_SERVICE_RUNTIME_STATE_VERSION_V1,
        SecretEnvelopeEncryptionV1, SecretEnvelopeV1, SoraAgentArtifactAllowRuleV1,
        SoraAgentAutonomyRunRecordV1, SoraAgentPersistentStateV1, SoraAgentRuntimeStatusV1,
        SoraContainerRuntimeV1, SoraDeploymentBundleV1, SoraHfBackendFamilyV1, SoraHfModelFormatV1,
        SoraHfPlacementHostAssignmentV1, SoraHfPlacementHostRoleV1, SoraHfPlacementHostStatusV1,
        SoraHfPlacementRecordV1, SoraHfPlacementStatusV1, SoraHfResourceProfileV1,
        SoraHfSharedLeaseMemberStatusV1, SoraHfSharedLeaseMemberV1, SoraHfSharedLeasePoolV1,
        SoraHfSharedLeaseStatusV1, SoraHfSourceRecordV1, SoraHfSourceStatusV1,
        SoraInrouGuestImageV1, SoraModelHostCapabilityRecordV1,
        SoraPublishedInrouGuestImageArtifactV1, SoraRolloutStageV1, SoraRouteVisibilityV1,
        SoraServiceConfigEntryV1, SoraServiceDeploymentStateV1, SoraServiceHandlerClassV1,
        SoraServiceHealthStatusV1, SoraServiceMailboxMessageV1, SoraServiceRolloutStateV1,
        SoraServiceRuntimeStateV1, SoraServiceSecretEntryV1,
    },
    sorafs::pin_registry::{
        ChunkerProfileHandle, ManifestDigest, ManifestRootCid, PinFeePayment, PinManifestRecord,
        PinPolicy, ReplicationOrderId, ReplicationOrderRecord, ReplicationOrderStatus,
    },
};
use iroha_primitives::{json::Json, numeric::Quantity};
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID};
use iroha_torii::sorafs::AdmissionRegistry;
use rand::rand_core::{TryCryptoRng, TryRngCore};
use serial_test::serial;
use sorafs_car::{
    CarBuildPlan, FileEntry,
    bundle_archive::{BundleArchiveFile, write_gzip_ustar},
    compute_chunk_plan_digest_sha3,
};

use sorafs_manifest::{
    AdvertEndpoint, AvailabilityTier, BLAKE3_256_MULTIHASH_CODE, CapabilityTlv, CapabilityType,
    CouncilSignature, DagCodecId, EndpointAdmissionV1, EndpointAttestationKind,
    EndpointAttestationV1, EndpointMetadata, EndpointMetadataKey, ManifestBuilder,
    PROVIDER_ADMISSION_ENVELOPE_VERSION_V1, PROVIDER_ADMISSION_PROPOSAL_VERSION_V1,
    PROVIDER_ADVERT_VERSION_V1, PathDiversityPolicy, PinPolicy as ManifestPinPolicy,
    ProviderAdmissionCouncilPolicy, ProviderAdmissionEnvelopeV1, ProviderAdmissionProposalV1,
    ProviderAdvertBodyV1, ProviderAdvertV1, ProviderCapabilityRangeV1, ProviderVrfPublicKeyV1,
    QosHints, RendezvousTopic, SignatureAlgorithm, StakePointer, StreamBudgetV1, TransportHintV1,
    XorQuantity, compute_advert_body_digest, compute_envelope_authorization_digest,
    compute_proposal_digest,
};

#[test]
fn cooldown_tracker_expires_history_and_fails_closed_at_its_hard_cap() {
    let mut attempts = BTreeMap::new();
    assert!(bounded_cooldown_allows_attempt(
        &mut attempts,
        &1_u8,
        100,
        10,
        2,
    ));
    assert!(!bounded_cooldown_allows_attempt(
        &mut attempts,
        &1_u8,
        109,
        10,
        2,
    ));
    assert!(bounded_cooldown_allows_attempt(
        &mut attempts,
        &2_u8,
        109,
        10,
        2,
    ));
    assert!(!bounded_cooldown_allows_attempt(
        &mut attempts,
        &3_u8,
        109,
        10,
        2,
    ));
    assert_eq!(attempts.len(), 2);

    assert!(bounded_cooldown_allows_attempt(
        &mut attempts,
        &3_u8,
        110,
        10,
        2,
    ));
    assert_eq!(attempts, BTreeMap::from([(2, 109), (3, 110)]));
}

#[test]
fn bounded_soracloud_http_response_accepts_exact_limit() -> Result<()> {
    for declared_length in [None, Some(8)] {
        let mut reader = io::Cursor::new(b"12345678");
        let body = read_soracloud_http_response_body_bounded(&mut reader, declared_length, 8)?;
        assert_eq!(body, b"12345678");
    }
    Ok(())
}

#[test]
fn bounded_soracloud_http_response_rejects_body_overflow() {
    let mut reader = io::Cursor::new(b"123456789");
    let error = read_soracloud_http_response_body_bounded(&mut reader, None, 8)
        .expect_err("max-plus-one response body must fail");
    assert!(
        error.to_string().contains("exceeds the 8-byte limit"),
        "unexpected error: {error:?}"
    );
}

#[test]
fn remote_hydration_http_client_does_not_follow_redirects() -> Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept redirect fixture request");
        let mut request = [0_u8; 1_024];
        let _ = stream.read(&mut request);
        write!(
            stream,
            "HTTP/1.1 302 Found\r\nLocation: http://{address}/target\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .expect("write redirect fixture response");
    });

    let response = build_remote_hydration_http_client()?
        .get(format!("http://{address}/source"))
        .send()?;
    handle.join().expect("redirect fixture thread");
    assert_eq!(response.status(), reqwest::StatusCode::FOUND);
    Ok(())
}

#[test]
fn provider_base_url_requires_public_https_origin_root() {
    for valid in [
        "provider.example",
        "provider.example/",
        "https://provider.example",
        "https://provider.example/",
        "https://8.8.8.8:8443/",
        "https://[2001:4860:4860::8888]/",
    ] {
        assert!(
            normalize_provider_base_url(valid).is_some(),
            "valid provider origin was rejected: {valid}"
        );
    }

    for invalid in [
        " http://provider.example",
        "http://provider.example",
        "https://user@provider.example/",
        "https://user:password@provider.example/",
        "https://provider.example/path",
        "https://provider.example/..",
        "https://provider.example/?query=1",
        "https://provider.example/#fragment",
        "https://*.provider.example/",
        "https://localhost/",
        "https://provider.localhost/",
        "https://127.0.0.1/",
        "https://10.0.0.1/",
        "https://172.16.0.1/",
        "https://192.168.0.1/",
        "https://169.254.1.1/",
        "https://224.0.0.1/",
        "https://0.0.0.0/",
        "https://[::1]/",
        "https://[fc00::1]/",
        "https://[fe80::1]/",
        "https://[ff02::1]/",
    ] {
        assert!(
            normalize_provider_base_url(invalid).is_none(),
            "invalid provider origin was accepted: {invalid}"
        );
    }
}

#[test]
fn remote_provider_test_fixture_url_allows_only_loopback_http() {
    assert!(
        normalize_provider_base_url("http://127.0.0.1:8080/").is_none(),
        "production normalizer must reject fixture HTTP"
    );
    assert!(
        normalize_remote_provider_base_url("http://127.0.0.1:8080/").is_some(),
        "test-only remote normalizer must admit a loopback fixture"
    );
    assert!(
        normalize_remote_provider_base_url("http://192.168.1.1:8080/").is_none(),
        "test-only remote normalizer must not admit non-loopback HTTP"
    );
}

#[test]
fn bounded_soracloud_http_response_rejects_oversized_header_before_reading() {
    struct PanicReader;

    impl io::Read for PanicReader {
        fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
            panic!("oversized Content-Length must reject before reading");
        }
    }

    let error = read_soracloud_http_response_body_bounded(&mut PanicReader, Some(9), 8)
        .expect_err("max-plus-one Content-Length must fail");
    assert!(
        error.to_string().contains("Content-Length 9"),
        "unexpected error: {error:?}"
    );
}

#[test]
fn bounded_soracloud_http_response_rejects_misreported_length() {
    for declared_length in [Some(7), Some(9)] {
        let mut reader = io::Cursor::new(b"12345678");
        let error = read_soracloud_http_response_body_bounded(&mut reader, declared_length, 16)
            .expect_err("misreported Content-Length must fail");
        assert!(
            error.to_string().contains("does not match Content-Length"),
            "unexpected error: {error:?}"
        );
    }
}

fn encoded_soracloud_response_len(
    operation: SoracloudHostOperationV1,
    payload: SoracloudHostResponsePayloadV1,
) -> usize {
    norito::to_bytes(&SoracloudHostResponseEnvelopeV1 {
        schema_version: SORACLOUD_HOST_RESPONSE_VERSION_V1,
        operation,
        payload,
    })
    .expect("encode Soracloud response fixture")
    .len()
}

fn assert_soracloud_response_bound_matches(
    operation: SoracloudHostOperationV1,
    payload: SoracloudHostResponsePayloadV1,
    shape: SoracloudResponseShape<'_>,
) {
    assert_eq!(
        soracloud_response_encoded_len_bound(operation, shape),
        Some(encoded_soracloud_response_len(operation, payload))
    );
}

fn run_low_gas_soracloud_syscall(
    host: &mut SoracloudIvmHost,
    syscall: u32,
    pointer_type: PointerType,
    request_payload: &[u8],
) -> Result<VMError> {
    let mut code = Vec::new();
    code.extend_from_slice(&ivm::encoding::wide::encode_syscallx(syscall).to_le_bytes());
    code.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());

    // SCALLX consumes five gas. The single remaining unit is deliberately
    // below the header-derived request quote, so dispatch must trap before
    // invoking the host syscall body.
    let mut vm = IVM::new(6);
    vm.load_code(&code)?;
    let request_tlv = make_pointer_tlv(pointer_type, request_payload);
    let request_ptr = vm.alloc_input_tlv(&request_tlv)?;
    vm.set_register(10, request_ptr);

    let error = vm
        .run_with_host(host)
        .expect_err("insufficient gas must reject the Soracloud syscall");
    assert_eq!(vm.register(10), request_ptr);
    Ok(error)
}

fn store_owned_heap_tlv(vm: &mut IVM, tlv: &[u8]) -> u64 {
    let pointer = vm
        .alloc_heap(u64::try_from(tlv.len()).expect("TLV length fits u64"))
        .expect("allocate owned HEAP TLV");
    vm.store_bytes(pointer, tlv).expect("store owned HEAP TLV");
    pointer
}

#[test]
fn soracloud_ivm_host_rejects_the_state_backed_axt_surface() -> Result<()> {
    let bundle = load_deployment_bundle_fixture()?;
    let temp_dir = tempfile::tempdir()?;
    let mut host = sample_ivm_host(&bundle, &temp_dir, "query", b"axt-boundary".to_vec());
    assert!(
        host.allows_syscall(ivm::SyscallPolicy::AbiV1, ivm_syscalls::SYSCALL_IROHA_HASH,),
        "state-free core helpers remain available"
    );

    for syscall in [
        ivm_syscalls::SYSCALL_AXT_BEGIN,
        ivm_syscalls::SYSCALL_AXT_TOUCH,
        ivm_syscalls::SYSCALL_AXT_COMMIT,
        ivm_syscalls::SYSCALL_VERIFY_DS_PROOF,
        ivm_syscalls::SYSCALL_USE_ASSET_HANDLE,
    ] {
        assert!(!host.allows_syscall(ivm::SyscallPolicy::AbiV1, syscall));

        let mut vm = IVM::new(u64::MAX);
        assert_eq!(
            host.prepare_syscall(syscall, &vm),
            Err(VMError::UnknownSyscall(syscall))
        );
        assert_eq!(
            host.syscall(syscall, &mut vm),
            Err(VMError::UnknownSyscall(syscall))
        );

        let mut code = Vec::new();
        code.extend_from_slice(&ivm::encoding::wide::encode_syscallx(syscall).to_le_bytes());
        code.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
        vm.load_code(&code)?;
        assert_eq!(
            vm.run_with_host(&mut host),
            Err(VMError::UnknownSyscall(syscall))
        );
    }
    Ok(())
}

#[test]
fn soracloud_request_decoder_accepts_owned_heap_and_rejects_unowned_heap() -> Result<()> {
    let bundle = load_deployment_bundle_fixture()?;
    let temp_dir = tempfile::tempdir()?;
    let host = sample_ivm_host(&bundle, &temp_dir, "query", b"request-decoder".to_vec());
    let request = SoracloudHostRequestEnvelopeV1 {
        schema_version: iroha_data_model::soracloud::SORACLOUD_HOST_REQUEST_VERSION_V1,
        operation: SoracloudHostOperationV1::ReadConfig,
        payload: SoracloudHostRequestPayloadV1::ReadConfig(
            iroha_data_model::soracloud::SoracloudReadConfigRequestV1 {
                config_name: "ui/settings".to_owned(),
            },
        ),
    };
    let payload = norito::to_bytes(&request)?;
    let tlv = make_pointer_tlv(PointerType::SoracloudRequest, &payload);

    let mut vm = IVM::new(u64::MAX);
    let pointer = store_owned_heap_tlv(&mut vm, &tlv);
    vm.set_register(10, pointer);
    let (decoded, request_bytes) = host.read_request_payload(
        &vm,
        SoracloudHostOperationV1::ReadConfig,
        SYSCALL_SORACLOUD_READ_CONFIG,
    )?;
    assert!(matches!(
        decoded,
        SoracloudHostRequestPayloadV1::ReadConfig(_)
    ));
    assert_eq!(request_bytes, payload.len());

    let mut forged = IVM::new(u64::MAX);
    forged.store_bytes(Memory::HEAP_START, &tlv)?;
    forged.set_register(10, Memory::HEAP_START);
    assert!(
        host.read_request_payload(
            &forged,
            SoracloudHostOperationV1::ReadConfig,
            SYSCALL_SORACLOUD_READ_CONFIG,
        )
        .is_err(),
        "an unallocated HEAP envelope must fail provenance validation"
    );
    assert_eq!(host.metering_query_count(), 0);
    assert_eq!(host.metering_allocation_count(), 0);
    Ok(())
}

#[test]
fn soracloud_public_input_spills_to_heap_from_heap_backed_name() -> Result<()> {
    let bundle = load_deployment_bundle_fixture()?;
    let temp_dir = tempfile::tempdir()?;
    let input_name: Name = "request_body".parse()?;
    let response_payload = vec![0xA5; Memory::INPUT_SIZE as usize + 1];
    let response_tlv = make_pointer_tlv(PointerType::Blob, &response_payload);
    let mut host = sample_ivm_host(&bundle, &temp_dir, "query", b"public-input".to_vec())
        .with_public_inputs(BTreeMap::from([(input_name.clone(), response_tlv)]));

    let mut code = Vec::new();
    code.extend_from_slice(
        &ivm::encoding::wide::encode_syscallx(ivm_syscalls::SYSCALL_GET_PUBLIC_INPUT).to_le_bytes(),
    );
    code.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    let mut vm = IVM::new(u64::MAX);
    vm.load_code(&code)?;
    let name_payload = norito::to_bytes(&input_name)?;
    let name_tlv = make_pointer_tlv(PointerType::Name, &name_payload);
    let name_pointer = store_owned_heap_tlv(&mut vm, &name_tlv);
    vm.set_register(10, name_pointer);
    vm.run_with_host(&mut host)?;

    let response_pointer = vm.register(10);
    assert!(
        (Memory::HEAP_START..Memory::INPUT_START).contains(&response_pointer),
        "oversized public input must use owned HEAP storage"
    );
    let response = vm.validate_tlv(response_pointer)?;
    assert_eq!(response.type_id, PointerType::Blob);
    assert_eq!(response.payload, response_payload.as_slice());
    Ok(())
}

#[test]
fn soracloud_vm_output_decoder_enforces_heap_ownership() -> Result<()> {
    let response_payload = vec![0x5A; Memory::INPUT_SIZE as usize + 1];
    let response_tlv = make_pointer_tlv(PointerType::Blob, &response_payload);
    let mut vm = IVM::new(u64::MAX);
    let response_pointer = vm.alloc_host_tlv(&response_tlv)?;
    assert!((Memory::HEAP_START..Memory::INPUT_START).contains(&response_pointer));
    vm.set_register(10, response_pointer);
    let (decoded, content_type) = decode_vm_output(&vm, "query", "read", "service", "v1")
        .map_err(|error| eyre::eyre!("{}", error.message))?;
    assert_eq!(decoded, response_payload);
    assert_eq!(content_type.as_deref(), Some("application/octet-stream"));

    let mut forged = IVM::new(u64::MAX);
    forged.store_bytes(Memory::HEAP_START, &response_tlv)?;
    forged.set_register(10, Memory::HEAP_START);
    assert!(
        decode_vm_output(&forged, "query", "read", "service", "v1").is_err(),
        "an unallocated HEAP response must fail provenance validation"
    );
    Ok(())
}

#[test]
fn soracloud_response_bounds_match_empty_response_shapes() {
    let hash = Hash::new(b"empty-response-shape");
    for (operation, payload, shape) in [
        (
            SoracloudHostOperationV1::ReadCommittedState,
            SoracloudHostResponsePayloadV1::ReadCommittedState(
                SoracloudReadCommittedStateResponseV1 { entry: None },
            ),
            SoracloudResponseShape::ReadCommittedState(None),
        ),
        (
            SoracloudHostOperationV1::EmitStateMutation,
            SoracloudHostResponsePayloadV1::EmitStateMutation(
                SoracloudEmitStateMutationResponseV1 {
                    mutation_commitment: hash,
                },
            ),
            SoracloudResponseShape::SingleHash,
        ),
        (
            SoracloudHostOperationV1::EmitMailboxMessage,
            SoracloudHostResponsePayloadV1::EmitMailboxMessage(
                SoracloudEmitMailboxMessageResponseV1 {
                    message_id: hash,
                    payload_commitment: hash,
                },
            ),
            SoracloudResponseShape::HashPair,
        ),
        (
            SoracloudHostOperationV1::AppendJournal,
            SoracloudHostResponsePayloadV1::AppendJournal(SoracloudAppendJournalResponseV1 {
                artifact_hash: hash,
            }),
            SoracloudResponseShape::SingleHash,
        ),
        (
            SoracloudHostOperationV1::PublishCheckpoint,
            SoracloudHostResponsePayloadV1::PublishCheckpoint(
                SoracloudPublishCheckpointResponseV1 {
                    artifact_hash: hash,
                },
            ),
            SoracloudResponseShape::SingleHash,
        ),
        (
            SoracloudHostOperationV1::ReadConfig,
            SoracloudHostResponsePayloadV1::ReadConfig(SoracloudReadConfigResponseV1 {
                found: false,
                payload_bytes: Vec::new(),
            }),
            SoracloudResponseShape::FoundPayload { payload_bytes: 0 },
        ),
        (
            SoracloudHostOperationV1::ReadSecretEnvelope,
            SoracloudHostResponsePayloadV1::ReadSecretEnvelope(
                SoracloudReadSecretEnvelopeResponseV1 { envelope: None },
            ),
            SoracloudResponseShape::SecretEnvelope(None),
        ),
        (
            SoracloudHostOperationV1::ReadSecret,
            SoracloudHostResponsePayloadV1::ReadSecret(SoracloudReadSecretResponseV1 {
                found: false,
                payload_bytes: Vec::new(),
            }),
            SoracloudResponseShape::FoundPayload { payload_bytes: 0 },
        ),
        (
            SoracloudHostOperationV1::ReadCredential,
            SoracloudHostResponsePayloadV1::ReadCredential(SoracloudReadCredentialResponseV1 {
                found: false,
                payload_bytes: Vec::new(),
            }),
            SoracloudResponseShape::FoundPayload { payload_bytes: 0 },
        ),
        (
            SoracloudHostOperationV1::EgressFetch,
            SoracloudHostResponsePayloadV1::EgressFetch(SoracloudEgressFetchResponseV1 {
                status_code: 200,
                content_type: None,
                body: Vec::new(),
                body_hash: Hash::new(b""),
            }),
            SoracloudResponseShape::Egress {
                content_type_bytes: None,
                body_bytes: 0,
            },
        ),
    ] {
        assert_soracloud_response_bound_matches(operation, payload, shape);
    }
}

#[test]
fn soracloud_response_bounds_match_maximal_host_response_shapes() {
    let payload_bytes = vec![0xA5; SORACLOUD_HOST_VARIABLE_RESPONSE_MAX_BYTES];
    assert_soracloud_response_bound_matches(
        SoracloudHostOperationV1::ReadConfig,
        SoracloudHostResponsePayloadV1::ReadConfig(SoracloudReadConfigResponseV1 {
            found: true,
            payload_bytes: payload_bytes.clone(),
        }),
        SoracloudResponseShape::FoundPayload {
            payload_bytes: payload_bytes.len(),
        },
    );

    let content_type = "x".repeat(SORACLOUD_EGRESS_CONTENT_TYPE_MAX_BYTES);
    assert_soracloud_response_bound_matches(
        SoracloudHostOperationV1::EgressFetch,
        SoracloudHostResponsePayloadV1::EgressFetch(SoracloudEgressFetchResponseV1 {
            status_code: u16::MAX,
            content_type: Some(content_type.clone()),
            body: payload_bytes.clone(),
            body_hash: Hash::new(&payload_bytes),
        }),
        SoracloudResponseShape::Egress {
            content_type_bytes: Some(content_type.len()),
            body_bytes: payload_bytes.len(),
        },
    );
}

#[test]
fn soracloud_response_bounds_match_adversarial_framing_boundaries() {
    let payload = vec![0x5A; 16_384];
    let entry = SoraServiceStateEntryV1 {
        schema_version: iroha_data_model::soracloud::SORA_SERVICE_STATE_ENTRY_VERSION_V1,
        service_name: "s".repeat(127).parse().expect("valid service name"),
        service_version: "v".repeat(128),
        binding_name: "b".repeat(16_383).parse().expect("valid binding name"),
        state_key: format!("/{}", "k".repeat(16_383)),
        encryption: iroha_data_model::soracloud::SoraStateEncryptionV1::FheCiphertext,
        payload: payload.clone(),
        payload_bytes: NonZeroU64::new(
            u64::try_from(payload.len()).expect("payload length fits u64"),
        )
        .expect("non-zero payload"),
        payload_commitment: Hash::new(&payload),
        fhe_public_key_digest: Some(Hash::new(b"public-key")),
        fhe_residual_multiple_bound: Some(u128::MAX),
        fhe_bound_mode: Some(iroha_data_model::soracloud::BfvCiphertextBoundModeV1::BoundedNoise),
        last_update_sequence: u64::MAX,
        governance_tx_hash: Hash::new(b"governance"),
        source_action: SoraServiceLifecycleActionV1::FheJobRun,
    };
    assert_soracloud_response_bound_matches(
        SoracloudHostOperationV1::ReadCommittedState,
        SoracloudHostResponsePayloadV1::ReadCommittedState(SoracloudReadCommittedStateResponseV1 {
            entry: Some(entry.clone()),
        }),
        SoracloudResponseShape::ReadCommittedState(Some(&entry)),
    );

    let envelope = SecretEnvelopeV1 {
        schema_version: SECRET_ENVELOPE_VERSION_V1,
        encryption: SecretEnvelopeEncryptionV1::ClientCiphertext,
        key_id: "k".repeat(128),
        key_version: std::num::NonZeroU32::new(u32::MAX).expect("non-zero key version"),
        nonce: vec![0x11; 127],
        ciphertext: vec![0x22; 128],
        commitment: Hash::new(vec![0x22; 128]),
        aad_digest: Some(Hash::new(b"aad")),
    };
    assert_soracloud_response_bound_matches(
        SoracloudHostOperationV1::ReadSecretEnvelope,
        SoracloudHostResponsePayloadV1::ReadSecretEnvelope(SoracloudReadSecretEnvelopeResponseV1 {
            envelope: Some(envelope.clone()),
        }),
        SoracloudResponseShape::SecretEnvelope(Some(&envelope)),
    );
}

#[test]
fn soracloud_response_bound_overflow_fails_closed() {
    assert_eq!(norito_byte_vec_encoded_len(usize::MAX), None);
    assert_eq!(norito_struct_encoded_len([usize::MAX]), None);
    assert_eq!(
        soracloud_response_encoded_len_bound(
            SoracloudHostOperationV1::ReadConfig,
            SoracloudResponseShape::FoundPayload {
                payload_bytes: usize::MAX,
            },
        ),
        None
    );
    assert_eq!(
        soracloud_response_encoded_len_bound(
            SoracloudHostOperationV1::EgressFetch,
            SoracloudResponseShape::Egress {
                content_type_bytes: Some(usize::MAX),
                body_bytes: usize::MAX,
            },
        ),
        None
    );
}

#[test]
fn prepared_runtime_cache_rejects_oversized_artifact_before_reading() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let artifact_path = temp_dir.path().join("oversized.to");
    let artifact = vec![0xA5; 65];
    fs::write(&artifact_path, &artifact)?;
    let cache = SoracloudPreparedRuntimeCache::new(
        64,
        NonZeroUsize::new(1).expect("non-zero runtime bound"),
    );

    let error = match cache.prepare(&artifact_path, Hash::new(&artifact)) {
        Ok(_) => panic!("oversized prepared artifact must fail closed"),
        Err(error) => error,
    };
    assert_eq!(error.kind, SoracloudRuntimeExecutionErrorKind::Internal);
    let stats = cache.stats();
    assert_eq!(stats.metadata_validations, 1);
    assert_eq!(stats.artifact_reads, 0);
    assert_eq!(stats.artifact_hashes, 0);
    assert_eq!(stats.contract_preparations, 0);
    assert_eq!(stats.prepared_entries, 0);
    assert_eq!(stats.retained_artifact_bytes, 0);
    assert_eq!(stats.idle_runtimes, 0);
    Ok(())
}

#[test]
fn artifact_cache_verification_rejects_substitution_and_size_overrun() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let cache_path = temp_dir.path().join("artifact.bin");
    let expected_bytes = b"authenticated-artifact";
    let expected_hash = Hash::new(expected_bytes);
    fs::write(&cache_path, expected_bytes)?;

    let fingerprint = verify_cached_soracloud_artifact(
        &cache_path,
        expected_hash,
        u64::try_from(expected_bytes.len())?,
    )
    .map_err(|error| eyre::eyre!("{}", error.message))?;
    assert_eq!(fingerprint.bytes, u64::try_from(expected_bytes.len())?);

    fs::write(&cache_path, b"substituted-artifact")?;
    let substituted = verify_cached_soracloud_artifact(&cache_path, expected_hash, u64::MAX)
        .expect_err("substituted cache bytes must fail");
    assert_eq!(
        substituted.kind,
        SoracloudRuntimeExecutionErrorKind::Internal
    );

    fs::write(&cache_path, expected_bytes)?;
    let oversized = verify_cached_soracloud_artifact(
        &cache_path,
        expected_hash,
        u64::try_from(expected_bytes.len() - 1)?,
    )
    .expect_err("cache bytes above their class budget must fail");
    assert_eq!(oversized.kind, SoracloudRuntimeExecutionErrorKind::Internal);
    Ok(())
}

#[cfg(unix)]
#[test]
fn artifact_cache_verification_rejects_symbolic_and_hard_links() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let target = temp_dir.path().join("target.bin");
    let symbolic = temp_dir.path().join("symbolic.bin");
    let hard = temp_dir.path().join("hard.bin");
    let bytes = b"authenticated-artifact";
    let expected_hash = Hash::new(bytes);
    fs::write(&target, bytes)?;
    std::os::unix::fs::symlink(&target, &symbolic)?;

    verify_cached_soracloud_artifact(&symbolic, expected_hash, u64::MAX)
        .expect_err("symbolic-link cache entry must fail");

    fs::hard_link(&target, &hard)?;
    verify_cached_soracloud_artifact(&hard, expected_hash, u64::MAX)
        .expect_err("multiply linked cache entry must fail");
    Ok(())
}

#[test]
fn artifact_plans_reverify_hash_named_cache_entries() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let mut bundle = load_deployment_bundle_fixture()?;
    bundle.service.artifacts.clear();
    let bundle_bytes = simple_soracloud_contract_artifact(&["query"]);
    bundle.container.bundle_hash = Hash::new(&bundle_bytes);
    let cache_path = temp_dir
        .path()
        .join(hash_cache_name(bundle.container.bundle_hash));
    let cache_budgets = iroha_config::parameters::actual::SoracloudRuntimeCacheBudgets::default();

    fs::write(&cache_path, b"substituted")?;
    let plans = build_artifact_plans(&bundle, temp_dir.path(), &cache_budgets);
    assert!(!plans[0].available_locally);

    fs::write(&cache_path, &bundle_bytes)?;
    let plans = build_artifact_plans(&bundle, temp_dir.path(), &cache_budgets);
    assert!(plans[0].available_locally);

    fs::write(&cache_path, b"changed-after-plan")?;
    assert!(
        verify_cached_soracloud_artifact(
            &cache_path,
            bundle.container.bundle_hash,
            cache_budgets.bundle_bytes.get(),
        )
        .is_err(),
        "a cache entry changed after planning must be rejected when hydration revalidates it"
    );
    Ok(())
}

#[test]
fn atomic_write_installs_complete_bytes_without_legacy_tmp_aliases() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let destination = temp_dir.path().join("state.json");
    let legacy_tmp = destination.with_extension("tmp");
    fs::write(&legacy_tmp, b"attacker-controlled")?;

    write_bytes_atomic(&destination, b"first")?;
    assert_eq!(fs::read(&destination)?, b"first");
    assert_eq!(fs::read(&legacy_tmp)?, b"attacker-controlled");
    write_bytes_atomic(&destination, b"second")?;
    assert_eq!(fs::read(&destination)?, b"second");
    assert_eq!(fs::read(&legacy_tmp)?, b"attacker-controlled");
    for entry in fs::read_dir(temp_dir.path())? {
        let entry = entry?;
        if entry.path() != legacy_tmp {
            assert!(
                !entry.file_name().to_string_lossy().ends_with(".tmp"),
                "owned atomic-write temporary files must not remain"
            );
        }
    }
    Ok(())
}

#[test]
fn portable_vm_bundle_block_stage_verifies_and_pads_before_replacement() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let cache_path = temp_dir.path().join("bundle.tgz");
    let bundle_bytes = b"authenticated-bundle";
    let expected_hash = Hash::new(bundle_bytes);
    fs::write(&cache_path, bundle_bytes)?;

    let (staged, exact_bytes) = stage_portable_vm_bundle_block_device(
        temp_dir.path(),
        &cache_path,
        expected_hash,
        u64::try_from(bundle_bytes.len())?,
    )?;
    assert_eq!(exact_bytes, u64::try_from(bundle_bytes.len())?);
    let staged_bytes = fs::read(&staged)?;
    assert_eq!(staged_bytes.len() % INROU_PORTABLE_BLOCK_SECTOR_BYTES, 0);
    assert_eq!(&staged_bytes[..bundle_bytes.len()], bundle_bytes);
    assert!(
        staged_bytes[bundle_bytes.len()..]
            .iter()
            .all(|byte| *byte == 0)
    );

    fs::write(&cache_path, b"substituted-bundle")?;
    let _ = stage_portable_vm_bundle_block_device(
        temp_dir.path(),
        &cache_path,
        expected_hash,
        u64::MAX,
    )
    .expect_err("substituted bundle must fail before replacing the verified block device");
    assert_eq!(fs::read(staged)?, staged_bytes);
    Ok(())
}

#[test]
fn portable_vm_cloud_init_seed_contains_only_nocloud_documents() -> Result<()> {
    let bundle = sample_inrou_test_bundle()?;
    let secret_bytes = b"portable-seed-secret-sentinel".to_vec();
    let mut deployment = sample_deployment_state(&bundle);
    deployment.service_secrets.insert(
        "db/portable-seed-password".to_owned(),
        SoraServiceSecretEntryV1 {
            schema_version: iroha_data_model::soracloud::SORA_SERVICE_SECRET_ENTRY_VERSION_V1,
            secret_name: "db/portable-seed-password".to_owned(),
            envelope: SecretEnvelopeV1 {
                schema_version: SECRET_ENVELOPE_VERSION_V1,
                encryption: SecretEnvelopeEncryptionV1::ClientCiphertext,
                key_id: "kms/portable-seed-test".to_owned(),
                key_version: std::num::NonZeroU32::new(1).expect("non-zero"),
                nonce: vec![1, 2, 3, 4],
                ciphertext: secret_bytes.clone(),
                commitment: Hash::new(&secret_bytes),
                aad_digest: None,
            },
            last_update_sequence: 1,
        },
    );
    let effective_env = build_effective_service_environment(&bundle, &deployment)?;
    assert!(
        effective_env
            .values()
            .all(|value| !value.contains("portable-seed-secret-sentinel"))
    );
    let (_plan_root, replica_plan, mut cache_key) =
        materialize_inrou_replica_plan_for_tests(&bundle)?;
    cache_key.effective_env = effective_env;
    let temp_dir = tempfile::tempdir()?;
    let user_data = build_inrou_user_data(&replica_plan, &cache_key, 8080, &[], None, None, None)?;
    assert!(!user_data.contains("portable-seed-secret-sentinel"));
    assert!(!user_data.contains("db/portable-seed-password"));
    assert!(!user_data.contains("kms/portable-seed-test"));
    let seed_root = write_inrou_cloud_init_documents(
        temp_dir.path(),
        &cache_key,
        &build_inrou_portable_network_config(),
        &user_data,
    )?;
    let mut members = fs::read_dir(&seed_root)?
        .map(|entry| entry.map(|entry| entry.file_name().to_string_lossy().into_owned()))
        .collect::<io::Result<Vec<_>>>()?;
    members.sort();
    assert_eq!(
        members,
        vec![
            "meta-data".to_owned(),
            "network-config".to_owned(),
            "user-data".to_owned()
        ]
    );
    assert!(!seed_root.join(INROU_PORTABLE_BUNDLE_BLOCK_MEMBER).exists());
    Ok(())
}

#[test]
fn portable_vm_qemu_args_attach_seed_and_bundle_read_only_without_url() -> Result<()> {
    let profile = portable_vm_guest_machine_profile(SoraInrouGuestIsaV1::X8664);
    let mut command = Command::new("qemu-system-test");
    append_portable_vm_vvfat_drive(&mut command, profile, Path::new("seed,documents"))?;
    append_portable_vm_drive_with_serial(
        &mut command,
        profile,
        "bundle",
        Path::new("bundle,verified.raw"),
        "raw",
        true,
        false,
        Some(INROU_PORTABLE_BUNDLE_DEVICE_SERIAL),
    )?;

    let args = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert!(args.iter().any(|arg| {
        arg == "driver=vvfat,node-name=seed,dir=seed,,documents,label=cidata,read-only=on"
    }));
    assert!(args.iter().any(|arg| arg == "virtio-blk-pci,drive=seed"));
    assert!(args.iter().any(|arg| {
        arg == "if=none,id=bundle,format=raw,readonly=on,discard=ignore,file=bundle,,verified.raw"
    }));
    assert!(
        args.iter()
            .any(|arg| arg == "virtio-blk-pci,drive=bundle,serial=sora_bundle")
    );
    assert!(
        args.iter()
            .all(|arg| !arg.contains("http://") && !arg.contains("https://"))
    );
    let kernel_cmdline = portable_vm_kernel_cmdline(profile);
    assert!(!kernel_cmdline.contains("ds=nocloud-net"));
    assert!(!kernel_cmdline.contains("http://"));
    assert!(!kernel_cmdline.contains("https://"));
    Ok(())
}

#[test]
fn native_inrou_bundle_extraction_replaces_stale_root_transactionally() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let cache_path = temp_dir.path().join("bundle.tgz");
    let bundle_root = temp_dir.path().join("bundle-root");
    let archive = canonical_inrou_test_archive(&[
        ("app/service", 0o755, b"#!/bin/sh\nexit 0\n"),
        ("data/version.txt", 0o644, b"v2\n"),
    ])?;
    let bundle_hash = Hash::new(&archive);
    fs::write(&cache_path, &archive)?;
    fs::create_dir(&bundle_root)?;
    fs::write(bundle_root.join("stale.txt"), b"stale")?;
    fs::write(bundle_root.join(".bundle_hash"), bundle_hash.to_string())?;

    ensure_native_bundle_extracted(
        &cache_path,
        bundle_hash,
        &bundle_root,
        "/app/service",
        canonical_inrou_test_archive_limits(),
    )?;

    assert_eq!(
        fs::read(bundle_root.join("app/service"))?,
        b"#!/bin/sh\nexit 0\n"
    );
    assert_eq!(fs::read(bundle_root.join("data/version.txt"))?, b"v2\n");
    assert!(!bundle_root.join("stale.txt").exists());
    assert!(!bundle_root.join(".bundle_hash").exists());
    #[cfg(unix)]
    assert_eq!(
        fs::metadata(bundle_root.join("app/service"))?
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
    assert_no_inrou_transaction_paths(temp_dir.path(), "bundle-root")?;

    fs::write(bundle_root.join("app/service"), b"tampered")?;
    ensure_native_bundle_extracted(
        &cache_path,
        Hash::new(&archive),
        &bundle_root,
        "/app/service",
        canonical_inrou_test_archive_limits(),
    )?;
    assert_eq!(
        fs::read(bundle_root.join("app/service"))?,
        b"#!/bin/sh\nexit 0\n"
    );
    assert_no_inrou_transaction_paths(temp_dir.path(), "bundle-root")
}

#[test]
fn native_inrou_bundle_rejection_preserves_live_root() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let cache_path = temp_dir.path().join("bundle.tgz");
    let bundle_root = temp_dir.path().join("bundle-root");
    let archive = canonical_inrou_test_archive(&[("app/not-the-entrypoint", 0o755, b"payload")])?;
    fs::write(&cache_path, &archive)?;
    fs::create_dir(&bundle_root)?;
    fs::write(bundle_root.join("live.txt"), b"keep-live")?;

    let error = ensure_native_bundle_extracted(
        &cache_path,
        Hash::new(&archive),
        &bundle_root,
        "/app/service",
        canonical_inrou_test_archive_limits(),
    )
    .expect_err("a bundle without its declared entrypoint must fail");

    assert!(error.to_string().contains("entrypoint"));
    assert_eq!(fs::read(bundle_root.join("live.txt"))?, b"keep-live");
    assert!(!bundle_root.join("app").exists());
    assert_no_inrou_transaction_paths(temp_dir.path(), "bundle-root")
}

#[cfg(unix)]
#[test]
fn native_inrou_bundle_rejects_linked_live_root_without_touching_target() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let cache_path = temp_dir.path().join("bundle.tgz");
    let bundle_root = temp_dir.path().join("bundle-root");
    let external = temp_dir.path().join("external");
    let archive = canonical_inrou_test_archive(&[("app/service", 0o755, b"new-service")])?;
    fs::write(&cache_path, &archive)?;
    fs::create_dir(&external)?;
    fs::write(external.join("sentinel"), b"external")?;
    std::os::unix::fs::symlink(&external, &bundle_root)?;

    let error = ensure_native_bundle_extracted(
        &cache_path,
        Hash::new(&archive),
        &bundle_root,
        "/app/service",
        canonical_inrou_test_archive_limits(),
    )
    .expect_err("a linked live root must fail closed");

    let error_chain = format!("{error:?}");
    assert!(
        error_chain.contains("not a real directory"),
        "unexpected linked-root failure: {error_chain}"
    );
    assert_eq!(fs::read(external.join("sentinel"))?, b"external");
    assert!(fs::symlink_metadata(&bundle_root)?.file_type().is_symlink());
    assert_no_inrou_transaction_paths(temp_dir.path(), "bundle-root")
}

#[test]
fn native_inrou_bundle_recovers_one_interrupted_backup_before_installing() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let cache_path = temp_dir.path().join("bundle.tgz");
    let bundle_root = temp_dir.path().join("bundle-root");
    let interrupted_backup = temp_dir
        .path()
        .join(".bundle-root.inrou-backup-interrupted");
    let archive = canonical_inrou_test_archive(&[("app/service", 0o755, b"recovered-service")])?;
    fs::write(&cache_path, &archive)?;
    fs::create_dir(&interrupted_backup)?;
    fs::write(interrupted_backup.join("old-live"), b"recover-me")?;

    ensure_native_bundle_extracted(
        &cache_path,
        Hash::new(&archive),
        &bundle_root,
        "/app/service",
        canonical_inrou_test_archive_limits(),
    )?;

    assert_eq!(
        fs::read(bundle_root.join("app/service"))?,
        b"recovered-service"
    );
    assert!(!bundle_root.join("old-live").exists());
    assert!(!interrupted_backup.exists());
    assert_no_inrou_transaction_paths(temp_dir.path(), "bundle-root")
}

#[cfg(unix)]
#[test]
fn atomic_write_replaces_destination_links_without_touching_alias_targets() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let external = temp_dir.path().join("external");
    let symbolic_destination = temp_dir.path().join("symbolic-destination");
    fs::write(&external, b"external")?;
    std::os::unix::fs::symlink(&external, &symbolic_destination)?;

    write_bytes_atomic(&symbolic_destination, b"replacement")?;
    assert_eq!(fs::read(&symbolic_destination)?, b"replacement");
    assert_eq!(fs::read(&external)?, b"external");
    assert!(
        !fs::symlink_metadata(&symbolic_destination)?
            .file_type()
            .is_symlink()
    );

    let hard_target = temp_dir.path().join("hard-target");
    let hard_destination = temp_dir.path().join("hard-destination");
    fs::write(&hard_target, b"hard-target")?;
    fs::hard_link(&hard_target, &hard_destination)?;
    write_bytes_atomic(&hard_destination, b"replacement")?;
    assert_eq!(fs::read(&hard_destination)?, b"replacement");
    assert_eq!(fs::read(&hard_target)?, b"hard-target");
    Ok(())
}

#[test]
fn prepared_runtime_cache_evicts_lru_artifact_at_byte_budget() -> Result<()> {
    let temp_dir = tempfile::tempdir()?;
    let first = simple_soracloud_contract_artifact(&["first"]);
    let second = simple_soracloud_contract_artifact(&["second"]);
    let first_path = temp_dir.path().join("first.to");
    let second_path = temp_dir.path().join("second.to");
    fs::write(&first_path, &first)?;
    fs::write(&second_path, &second)?;
    let byte_budget = u64::try_from(first.len().max(second.len()))?;
    let cache = SoracloudPreparedRuntimeCache::new(
        byte_budget,
        NonZeroUsize::new(2).expect("non-zero runtime bound"),
    );

    cache
        .prepare(&first_path, Hash::new(&first))
        .map_err(|error| eyre::eyre!("{}", error.message))?;
    cache
        .prepare(&second_path, Hash::new(&second))
        .map_err(|error| eyre::eyre!("{}", error.message))?;

    let stats = cache.stats();
    assert_eq!(stats.metadata_validations, 4);
    assert_eq!(stats.artifact_reads, 2);
    assert_eq!(stats.artifact_hashes, 2);
    assert_eq!(stats.contract_preparations, 2);
    assert_eq!(stats.runtime_allocations, 2);
    assert_eq!(stats.prepared_loads, 2);
    assert_eq!(stats.template_builds, 2);
    assert_eq!(stats.invalidations, 0);
    assert_eq!(stats.evictions, 1);
    assert_eq!(stats.prepared_entries, 1);
    assert_eq!(stats.retained_artifact_bytes, u64::try_from(second.len())?);
    assert_eq!(stats.idle_runtimes, 1);
    Ok(())
}

#[test]
fn runtime_error_summary_includes_nested_causes() {
    let error = eyre::eyre!("serial console: missing python3")
        .wrap_err("Inrou PortableVm failed healthcheck during startup")
        .wrap_err("start inrou Soracloud service `hayahi_live` revision `v1` replica 1");

    let summary = runtime_error_summary(&error);

    assert!(summary.contains("start inrou Soracloud service"));
    assert!(summary.contains("Inrou PortableVm failed healthcheck during startup"));
    assert!(summary.contains("serial console: missing python3"));
}

#[test]
fn runtime_provenance_signature_verifies() -> Result<()> {
    let payload = encode_model_host_heartbeat_provenance_payload(&ALICE_ID, 123)?;
    let signature = sign_soracloud_runtime_provenance(
        &ALICE_KEYPAIR,
        &payload,
        "sign test Soracloud runtime provenance",
    )?;

    signature.verify(ALICE_KEYPAIR.public_key(), &payload)?;
    Ok(())
}

#[test]
fn runtime_submission_transaction_checked_signing_verifies() -> Result<()> {
    let authority = AccountId::new(ALICE_KEYPAIR.public_key().clone());
    let payload = build_soracloud_runtime_submission_payload(
        ChainId::from("soracloud-runtime-sign-test"),
        authority.clone(),
        InstructionBox::from(Log::new(Level::INFO, "checked runtime signing".into())),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        "/internal/soracloud/runtime/test",
    )?;
    let tx = sign_soracloud_runtime_submission_payload(
        payload,
        &ALICE_KEYPAIR,
        "/internal/soracloud/runtime/test",
    )?;

    tx.verify_signature()
        .wrap_err("verify checked Soracloud runtime submission signature")?;
    assert_eq!(tx.authority(), &authority);
    Ok(())
}

struct FailingUploadedModelRng;

#[derive(Debug)]
struct FailingUploadedModelRngError;

impl fmt::Display for FailingUploadedModelRngError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("failing uploaded model RNG")
    }
}

impl TryRngCore for FailingUploadedModelRng {
    type Error = FailingUploadedModelRngError;

    fn try_next_u32(&mut self) -> std::result::Result<u32, Self::Error> {
        Err(FailingUploadedModelRngError)
    }

    fn try_next_u64(&mut self) -> std::result::Result<u64, Self::Error> {
        Err(FailingUploadedModelRngError)
    }

    fn try_fill_bytes(&mut self, _dst: &mut [u8]) -> std::result::Result<(), Self::Error> {
        Err(FailingUploadedModelRngError)
    }
}

impl TryCryptoRng for FailingUploadedModelRng {}

#[test]
fn uploaded_model_encryption_secret_reports_rng_failure() {
    let mut rng = FailingUploadedModelRng;

    let error = generate_uploaded_model_encryption_secret_with_rng(&mut rng)
        .expect_err("RNG failure must be reported");

    assert_eq!(error.kind(), io::ErrorKind::Other);
    assert!(
        error
            .to_string()
            .contains("uploaded model encryption key OS RNG failed")
    );
    assert!(error.to_string().contains("failing uploaded model RNG"));
}

use sorafs_node::{NodeHandle, config::StorageConfig};

#[test]
fn local_read_snapshot_allows_bounded_lag_but_rejects_wrong_tip() {
    let committed = Hash::prehashed([0x11; Hash::LENGTH]);
    let stale = Hash::prehashed([0x22; Hash::LENGTH]);

    assert!(local_read_snapshot_covers_committed_state(
        100,
        Some(committed),
        100,
        Some(committed),
    ));
    assert!(!local_read_snapshot_covers_committed_state(
        100,
        Some(stale),
        100,
        Some(committed),
    ));
    assert!(local_read_snapshot_covers_committed_state(
        99,
        Some(stale),
        100,
        Some(committed),
    ));
    assert!(!local_read_snapshot_covers_committed_state(
        100_u64.saturating_sub(SORACLOUD_LOCAL_READ_MAX_SNAPSHOT_LAG_BLOCKS + 1),
        Some(stale),
        100,
        Some(committed),
    ));
    assert!(!local_read_snapshot_covers_committed_state(
        101,
        Some(stale),
        100,
        Some(committed),
    ));
}

fn load_deployment_bundle_fixture() -> Result<SoraDeploymentBundleV1> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/soracloud/sora_deployment_bundle_v1.json");
    let raw = fs::read_to_string(path)?;
    Ok(norito::json::from_str(&raw)?)
}

fn load_http_inrou_bundle_fixture() -> Result<SoraDeploymentBundleV1> {
    let mut bundle = load_deployment_bundle_fixture()?;
    bundle.container.runtime = SoraContainerRuntimeV1::Inrou;
    bundle.service.execution_plane =
        iroha_data_model::soracloud::SoraServiceExecutionPlaneV1::HttpService;
    bundle.service.state_bindings.clear();
    bundle.service.handlers.clear();
    Ok(bundle)
}

fn load_agent_manifest_fixture() -> Result<AgentApartmentManifestV1> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/soracloud/agent_apartment_manifest_v1.json");
    let raw = fs::read_to_string(path)?;
    Ok(norito::json::from_str(&raw)?)
}

fn test_state() -> Result<Arc<State>> {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    Ok(Arc::new(State::new_for_testing(World::new(), kura, query)))
}

fn test_world(state: &mut Arc<State>) -> &mut World {
    &mut Arc::get_mut(state).expect("unique test state").world
}

fn insert_service_revision_fixture(world: &mut World, bundle: &SoraDeploymentBundleV1) {
    world.soracloud_service_revisions_mut_for_testing().insert(
        (
            bundle.service.service_name.to_string(),
            bundle.service.service_version.clone(),
        ),
        bundle.clone(),
    );
}

fn insert_service_deployment_fixture(world: &mut World, bundle: &SoraDeploymentBundleV1) -> u64 {
    insert_service_revision_fixture(world, bundle);
    let deployment = sample_deployment_state(bundle);
    let process_generation = deployment.process_generation;
    world
        .soracloud_service_deployments_mut_for_testing()
        .insert(bundle.service.service_name.clone(), deployment);
    process_generation
}

fn insert_service_runtime_fixture(world: &mut World, bundle: &SoraDeploymentBundleV1) {
    insert_service_deployment_fixture(world, bundle);
    world.soracloud_service_runtime_mut_for_testing().insert(
        bundle.service.service_name.clone(),
        sample_runtime_state(bundle),
    );
}

#[test]
fn soracloud_runtime_submission_payload_binds_fee_intent_without_legacy_metadata() -> Result<()> {
    let authority = AccountId::new(ALICE_KEYPAIR.public_key().clone());
    let intent = iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None);
    let payload = build_soracloud_runtime_submission_payload(
        ChainId::from("soracloud-runtime-fee-intent-test"),
        authority,
        InstructionBox::from(Log::new(Level::INFO, "fee intent".into())),
        intent.clone(),
        "/internal/soracloud/runtime/test",
    )?;

    assert_eq!(payload.fee_payment, intent);
    assert!(payload.metadata.get("gas_asset_id").is_none());
    assert!(payload.metadata.get("fee_sponsor").is_none());
    Ok(())
}

#[test]
fn soracloud_runtime_submission_builds_exact_sponsor_revision() {
    let program_id = iroha_data_model::nexus::FeeSponsorProgramId::new(
        AccountId::new(ALICE_KEYPAIR.public_key().clone()),
        "runtime".parse().expect("program name"),
    );
    let submission = iroha_config::parameters::actual::SoracloudRuntimeSubmission {
        fee_payer: iroha_config::parameters::actual::SoracloudRuntimeFeePayer::Sponsor {
            program_id: program_id.clone(),
            program_revision: 7,
        },
        signer: None,
    };

    let iroha_data_model::transaction::FeePaymentIntent::Sponsor(intent) =
        submission.fee_payment_intent()
    else {
        panic!("sponsor config must create a sponsor fee intent");
    };
    assert_eq!(intent.program_id, program_id);
    assert_eq!(intent.program_revision, 7);
}

fn sample_hf_resource_profile_for_tests() -> SoraHfResourceProfileV1 {
    SoraHfResourceProfileV1 {
        required_model_bytes: 3 * 1024 * 1024 * 1024,
        backend_family: SoraHfBackendFamilyV1::Transformers,
        model_format: SoraHfModelFormatV1::Safetensors,
        disk_cache_bytes_floor: 4 * 1024 * 1024 * 1024,
        ram_bytes_floor: 4 * 1024 * 1024 * 1024,
        vram_bytes_floor: 0,
    }
}

fn sample_agent_record() -> Result<SoraAgentApartmentRecordV1> {
    let manifest = load_agent_manifest_fixture()?;
    Ok(SoraAgentApartmentRecordV1 {
        schema_version: SORA_AGENT_APARTMENT_RECORD_VERSION_V1,
        manifest_hash: Hash::prehashed([0xAA; Hash::LENGTH]),
        status: SoraAgentRuntimeStatusV1::Running,
        deployed_sequence: 1,
        lease_started_sequence: 1,
        lease_expires_sequence: 42,
        last_renewed_sequence: 1,
        restart_count: 0,
        last_restart_sequence: None,
        last_restart_reason: None,
        process_generation: 7,
        process_started_sequence: 1,
        last_active_sequence: 9,
        last_checkpoint_sequence: None,
        checkpoint_count: 0,
        persistent_state: SoraAgentPersistentStateV1 {
            total_bytes: 0,
            key_sizes: BTreeMap::new(),
        },
        revoked_policy_capabilities: BTreeSet::from(["wallet.sign".to_string()]),
        pending_wallet_requests: BTreeMap::new(),
        wallet_daily_spend: BTreeMap::new(),
        mailbox_queue: Vec::new(),
        autonomy_budget_ceiling_units: 500,
        autonomy_budget_remaining_units: 325,
        artifact_allowlist: BTreeMap::new(),
        autonomy_run_history: Vec::new(),
        manifest,
    })
}

fn sample_runtime_state(bundle: &SoraDeploymentBundleV1) -> SoraServiceRuntimeStateV1 {
    SoraServiceRuntimeStateV1 {
        schema_version: SORA_SERVICE_RUNTIME_STATE_VERSION_V1,
        service_name: bundle.service.service_name.clone(),
        active_service_version: bundle.service.service_version.clone(),
        health_status: SoraServiceHealthStatusV1::Healthy,
        load_factor_bps: 425,
        materialized_bundle_hash: bundle.container.bundle_hash,
        rollout_handle: None,
        pending_mailbox_message_count: 3,
        last_receipt_id: None,
    }
}

fn sample_deployment_state(bundle: &SoraDeploymentBundleV1) -> SoraServiceDeploymentStateV1 {
    let service_lease = (bundle.service.execution_plane
        == iroha_data_model::soracloud::SoraServiceExecutionPlaneV1::HttpService)
        .then_some(iroha_data_model::soracloud::SoraServiceLeaseStateV1 {
            schema_version: iroha_data_model::soracloud::SORA_SERVICE_LEASE_STATE_VERSION_V1,
            status: iroha_data_model::soracloud::SoraServiceLeaseStatusV1::Active,
            quota_class: "taira-open".to_owned(),
            deployment_deposit: "1".parse().expect("deployment deposit"),
            prepaid_runtime_balance: "50".parse().expect("runtime balance"),
            runtime_price_per_sequence: "0.00025".parse().expect("runtime price"),
            storage_price_per_gib_sequence: "0.000025".parse().expect("storage price"),
            egress_price_per_mib: "0.000005".parse().expect("egress price"),
            lease_started_sequence: 0,
            lease_expires_sequence: 100,
            last_billed_sequence: 0,
            accounted_egress_bytes: 0,
            last_status_reason: None,
        });
    SoraServiceDeploymentStateV1 {
        schema_version: SORA_SERVICE_DEPLOYMENT_STATE_VERSION_V1,
        service_name: bundle.service.service_name.clone(),
        current_service_version: bundle.service.service_version.clone(),
        current_service_manifest_hash: bundle.service.container.manifest_hash,
        current_container_manifest_hash: bundle.service.container.manifest_hash,
        revision_count: 1,
        process_generation: 5,
        process_started_sequence: 11,
        active_rollout: None,
        last_rollout: None,
        config_generation: 0,
        secret_generation: 0,
        service_configs: BTreeMap::new(),
        service_secrets: BTreeMap::new(),
        service_lease,
        lease_volume_states: Vec::new(),
    }
}

fn soracloud_entrypoint(name: &str, entry_pc: u64) -> ivm::EmbeddedEntrypointDescriptor {
    ivm::EmbeddedEntrypointDescriptor {
        name: name.to_owned(),
        kind: EntryPointKind::View,
        params: Vec::new(),
        argument_schema: None,
        return_type: None,
        return_schema: None,
        permission: None,
        read_keys: Vec::new(),
        write_keys: Vec::new(),
        access_hints_complete: Some(true),
        access_hints_skipped: Vec::new(),
        triggers: Vec::new(),
        entry_pc,
    }
}

fn soracloud_contract_artifact_with_words(entrypoints: &[&str], code_words: &[u32]) -> Vec<u8> {
    let metadata = ivm::ProgramMetadata {
        version_major: 1,
        version_minor: 1,
        mode: 0,
        vector_length: 0,
        max_cycles: 0,
        abi_version: 1,
    };
    let contract_interface = ivm::EmbeddedContractInterfaceV1 {
        seiyaku_name: "TestContract".to_owned(),
        compiler_fingerprint: "irohad-soracloud-tests".to_owned(),
        abi_hash: ivm::syscalls::compute_abi_hash(ivm::SyscallPolicy::AbiV1),
        features_bitmap: 0,
        access_set_hints: None,
        kotoba: Vec::new(),
        entrypoints: entrypoints
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let entry_pc = u64::try_from(index)
                    .expect("test entrypoint index fits u64")
                    .checked_mul(4)
                    .expect("test entrypoint pc fits u64");
                soracloud_entrypoint(name, entry_pc)
            })
            .collect(),
        error_codes: Vec::new(),
        states: Vec::new(),
    };
    let mut bytes = metadata.encode();
    bytes.extend_from_slice(&contract_interface.encode_section());
    for word in code_words {
        bytes.extend_from_slice(&word.to_le_bytes());
    }
    bytes
}

fn simple_soracloud_contract_artifact(entrypoints: &[&str]) -> Vec<u8> {
    let code_words = vec![ivm::encoding::wide::encode_halt(); entrypoints.len()];
    soracloud_contract_artifact_with_words(entrypoints, &code_words)
}

fn bundle_handler(
    bundle: &SoraDeploymentBundleV1,
    handler_name: &str,
) -> iroha_data_model::soracloud::SoraServiceHandlerV1 {
    bundle
        .service
        .handlers
        .iter()
        .find(|handler| handler.handler_name.as_ref() == handler_name)
        .cloned()
        .expect("fixture handler must exist")
}

fn sample_mailbox_message(
    bundle: &SoraDeploymentBundleV1,
    handler_name: &str,
    payload_bytes: Vec<u8>,
) -> SoraServiceMailboxMessageV1 {
    let payload_commitment = Hash::new(&payload_bytes);
    SoraServiceMailboxMessageV1 {
        schema_version: SORA_SERVICE_MAILBOX_MESSAGE_VERSION_V1,
        message_id: Hash::new(Encode::encode(&(
            "soracloud.runtime.tests.mailbox",
            bundle.service.service_name.as_ref(),
            handler_name,
            payload_commitment,
        ))),
        from_service: "scheduler".parse().expect("literal name"),
        from_handler: "dispatch".parse().expect("literal name"),
        to_service: bundle.service.service_name.clone(),
        to_handler: handler_name.parse().expect("fixture handler name"),
        payload_bytes,
        payload_commitment,
        enqueue_sequence: 6,
        available_after_sequence: 6,
        expires_at_sequence: None,
    }
}

fn sample_ordered_mailbox_request(
    bundle: &SoraDeploymentBundleV1,
    handler_name: &str,
    mailbox_message: SoraServiceMailboxMessageV1,
) -> SoracloudOrderedMailboxExecutionRequest {
    SoracloudOrderedMailboxExecutionRequest {
        observed_height: 0,
        observed_block_hash: None,
        execution_sequence: 7,
        deployment: sample_deployment_state(bundle),
        bundle: bundle.clone(),
        handler: Some(bundle_handler(bundle, handler_name)),
        mailbox_message,
        runtime_state: Some(sample_runtime_state(bundle)),
        authoritative_pending_mailbox_messages: 1,
    }
}

fn sample_ordered_request(
    bundle: &SoraDeploymentBundleV1,
    handler_name: &str,
    payload_bytes: Vec<u8>,
) -> SoracloudOrderedMailboxExecutionRequest {
    sample_ordered_mailbox_request(
        bundle,
        handler_name,
        sample_mailbox_message(bundle, handler_name, payload_bytes),
    )
}

fn sample_inrou_test_bundle() -> Result<SoraDeploymentBundleV1> {
    let mut bundle = load_http_inrou_bundle_fixture()?;
    bundle.container.inrou = Some(iroha_data_model::soracloud::SoraInrouManifestV1 {
        schema_version: iroha_data_model::soracloud::SORA_INROU_MANIFEST_VERSION_V1,
        guest_os: iroha_data_model::soracloud::SoraInrouGuestOsV1::DebianSlim,
        guest_images: BTreeMap::from([
            (
                SoraInrouGuestIsaV1::X8664,
                SoraInrouGuestImageV1 {
                    kernel_image_path: "/inrou/x86_64/vmlinux".to_owned(),
                    rootfs_image_path: "/inrou/x86_64/rootfs.ext4".to_owned(),
                    initrd_image_path: Some("/inrou/x86_64/initrd.img".to_owned()),
                    distribution: Default::default(),
                    published_artifact: None,
                },
            ),
            (
                SoraInrouGuestIsaV1::Aarch64,
                SoraInrouGuestImageV1 {
                    kernel_image_path: "/inrou/aarch64/vmlinux".to_owned(),
                    rootfs_image_path: "/inrou/aarch64/rootfs.ext4".to_owned(),
                    initrd_image_path: Some("/inrou/aarch64/initrd.img".to_owned()),
                    distribution: Default::default(),
                    published_artifact: None,
                },
            ),
        ]),
        bootstrap_user_data_path: Some("/inrou/bootstrap-user-data.yml".to_owned()),
        ssh_authorized_keys: vec!["ssh-ed25519 AAAATESTKEY soracloud-tests".to_owned()],
    });
    bundle.container.entrypoint = "/bin/sh".to_owned();
    bundle.container.args = vec!["-lc".to_owned(), "echo inrou-test".to_owned()];
    bundle.container.capabilities.network = SoraNetworkPolicyV1::Open;
    bundle.container.lifecycle.start_grace_secs = std::num::NonZeroU32::new(180).expect("nonzero");
    bundle.service.replicas = std::num::NonZeroU16::new(1).expect("replica");
    bundle.service.artifacts.clear();
    bundle.service.lease_volumes = vec![
        iroha_data_model::soracloud::SoraLeaseVolumeBindingV1 {
            volume_name: "root_disk".parse().expect("volume"),
            kind: SoraLeaseVolumeKindV1::PersistentRootLeaseVolume,
            storage_class: iroha_data_model::sorafs::pin_registry::StorageClass::Warm,
            mount_path: "/".to_owned(),
            max_total_bytes: std::num::NonZeroU64::new(16 * 1024 * 1024 * 1024).expect("bytes"),
        },
        iroha_data_model::soracloud::SoraLeaseVolumeBindingV1 {
            volume_name: "index_state".parse().expect("volume"),
            kind: SoraLeaseVolumeKindV1::ServiceLeaseVolume,
            storage_class: iroha_data_model::sorafs::pin_registry::StorageClass::Warm,
            mount_path: "/var/lib/ton-indexer".to_owned(),
            max_total_bytes: std::num::NonZeroU64::new(128 * 1024 * 1024).expect("bytes"),
        },
    ];
    Ok(bundle)
}

fn sample_inrou_runtime_plan(
    bundle: &SoraDeploymentBundleV1,
    selected_guest_isa: SoraInrouGuestIsaV1,
) -> SoracloudRuntimeInrouPlan {
    let inrou = bundle
        .container
        .inrou
        .as_ref()
        .expect("Inrou fixture manifest");
    let image = inrou
        .guest_images
        .get(&selected_guest_isa)
        .expect("selected guest-image fixture");
    SoracloudRuntimeInrouPlan {
        guest_os: inrou.guest_os,
        selected_backend: SoraInrouRuntimeBackendV1::PortableVm,
        selected_guest_isa,
        kernel_image_path: image.kernel_image_path.clone(),
        rootfs_image_path: image.rootfs_image_path.clone(),
        initrd_image_path: image.initrd_image_path.clone(),
        bootstrap_user_data_path: inrou.bootstrap_user_data_path.clone(),
        ssh_authorized_keys: inrou.ssh_authorized_keys.clone(),
        root_volume_name: "root_disk".to_owned(),
    }
}

fn insert_inrou_service_placement_fixture(
    state: &mut Arc<State>,
    bundle: &SoraDeploymentBundleV1,
    local_peer_id: &str,
    replica_slots: std::ops::RangeInclusive<u16>,
) {
    let selected_guest_isa = current_host_inrou_guest_isa();
    let placements = replica_slots
        .into_iter()
        .map(|replica_slot| SoraInrouReplicaPlacementV1 {
            replica_slot,
            validator_account_id: ALICE_ID.clone(),
            peer_id: local_peer_id.to_owned(),
            selected_backend: SoraInrouRuntimeBackendV1::PortableVm,
            selected_guest_isa,
            selected_geography_tag: None,
            selection_latency_ms: None,
        })
        .collect::<Vec<_>>();
    Arc::get_mut(state)
        .expect("unique test state")
        .world
        .soracloud_inrou_service_placements_mut_for_testing()
        .insert(
            (
                bundle.service.service_name.to_string(),
                bundle.service.service_version.clone(),
            ),
            iroha_data_model::soracloud::SoraInrouServicePlacementRecordV1 {
                schema_version:
                    iroha_data_model::soracloud::SORA_INROU_SERVICE_PLACEMENT_RECORD_VERSION_V1,
                service_name: bundle.service.service_name.clone(),
                service_version: bundle.service.service_version.clone(),
                desired_replica_count: bundle.service.replicas.get(),
                eligible_validator_count: 1,
                placements,
                reconciled_at_ms: 1,
                last_error: None,
            },
        );
}

fn materialize_inrou_replica_plan_for_tests(
    bundle: &SoraDeploymentBundleV1,
) -> Result<(
    tempfile::TempDir,
    SoracloudRuntimeServicePlan,
    HostedHttpWorkerCacheKey,
)> {
    let mut state = test_state()?;
    let local_peer_id = "12D3KooWPortableVmReplicaPlanFixture";
    let process_generation = insert_service_deployment_fixture(test_world(&mut state), bundle);
    insert_inrou_service_placement_fixture(&mut state, bundle, local_peer_id, 1..=1);

    let temp_dir = tempfile::tempdir()?;
    let manager = test_local_runtime_manager(&temp_dir, &state, local_peer_id);
    manager.reconcile_once()?;

    let service_dir = temp_dir
        .path()
        .join("services")
        .join(sanitize_path_component(
            bundle.service.service_name.as_ref(),
        ))
        .join(sanitize_path_component(&bundle.service.service_version));
    let replica_plan: SoracloudRuntimeServicePlan = read_json_optional(
        service_dir
            .join("replicas/replica-0001/runtime_plan.json")
            .as_path(),
    )?
    .expect("replica runtime plan");
    let cache_key = HostedHttpWorkerCacheKey {
        runtime: bundle.container.runtime,
        backend: replica_plan
            .inrou
            .as_ref()
            .map(|inrou| inrou.selected_backend),
        guest_isa: replica_plan
            .inrou
            .as_ref()
            .map(|inrou| inrou.selected_guest_isa),
        service_name: bundle.service.service_name.to_string(),
        service_version: bundle.service.service_version.clone(),
        replica_slot: 1,
        bundle_hash: replica_plan.bundle_hash.clone(),
        bundle_path: replica_plan.bundle_path.clone(),
        entrypoint: replica_plan.entrypoint.clone(),
        process_generation,
        args: bundle.container.args.clone(),
        effective_env: replica_plan.effective_env.clone(),
        healthcheck_path: bundle.container.lifecycle.healthcheck_path.clone(),
        service_data_dir: build_native_service_data_dir(
            temp_dir.path(),
            bundle.service.service_name.as_ref(),
        ),
    };
    Ok((temp_dir, replica_plan, cache_key))
}

fn wait_for_hosted_http_runtime_state_to_be_healthy(
    manager: &SoracloudRuntimeManager,
    service_dir: &Path,
    healthcheck_path: Option<&str>,
    timeout: Duration,
) -> Result<SoracloudHostedHttpRuntimeStateV1> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let runtime_state =
            read_hosted_http_runtime_state(service_dir)?.expect("hosted runtime state");
        let replica_health_ok = runtime_state.replicas.iter().all(|replica| {
            replica.health_status == SoraServiceHealthStatusV1::Healthy
                && replica.listen_base_url.as_deref().is_some_and(|base_url| {
                    probe_hosted_http_health(base_url, healthcheck_path).is_ok()
                })
        });
        if runtime_state.health_status == SoraServiceHealthStatusV1::Healthy && replica_health_ok {
            return Ok(runtime_state);
        }
        if std::time::Instant::now() >= deadline {
            let replica_errors = runtime_state
                .replicas
                .iter()
                .map(|replica| {
                    format!(
                        "slot {}: status={:?}, error={:?}, listen_base_url={:?}",
                        replica.replica_slot,
                        replica.health_status,
                        replica.last_error,
                        replica.listen_base_url,
                    )
                })
                .collect::<Vec<_>>()
                .join("; ");
            let worker_diagnostics = manager
                .hosted_http_workers
                .lock()
                .iter()
                .map(|((service_name, service_version, replica_slot), worker)| {
                    let guard = worker.lock();
                    format!(
                        "{service_name}@{service_version} replica {replica_slot}: pid={:?}, url={}, stderr={}",
                        guard.pid(),
                        guard.listen_base_url,
                        stderr_log_excerpt(&guard.stderr_log_path),
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let replica_log_diagnostics = runtime_state
                .replicas
                .iter()
                .map(|replica| {
                    let replica_dir = service_dir.join(format!(
                        "replicas/replica-{slot:04}",
                        slot = replica.replica_slot
                    ));
                    format!(
                        "slot {} stderr={} console={}",
                        replica.replica_slot,
                        stderr_log_excerpt(&replica_dir.join("inrou.stderr.log")),
                        stderr_log_excerpt(&replica_dir.join("inrou.console.log")),
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            eyre::bail!(
                "timed out waiting for hosted HTTP runtime state to become healthy: service_status={:?}, service_error={:?}, replica_statuses=[{}]\nworker diagnostics:\n{worker_diagnostics}\nreplica logs:\n{replica_log_diagnostics}",
                runtime_state.health_status,
                runtime_state.last_error,
                replica_errors,
            );
        }
        thread::sleep(Duration::from_millis(250));
        manager.reconcile_once()?;
    }
}

fn canonical_inrou_test_archive(files: &[(&str, u32, &[u8])]) -> Result<Vec<u8>> {
    let files = files
        .iter()
        .map(|(path, mode, payload)| BundleArchiveFile::new(path, *mode, payload))
        .collect::<Vec<_>>();
    Ok(write_gzip_ustar(Vec::new(), &files)?)
}

fn canonical_inrou_test_archive_limits() -> BundleArchiveLimits {
    BundleArchiveLimits {
        max_compressed_bytes: 1 << 20,
        max_decoded_bytes: 1 << 20,
        max_entries: 64,
        max_file_bytes: 1 << 20,
        max_total_file_bytes: 1 << 20,
    }
}

fn assert_no_inrou_transaction_paths(parent: &Path, root_name: &str) -> Result<()> {
    let prefix = format!(".{root_name}.inrou-");
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        assert!(
            !entry.file_name().to_string_lossy().starts_with(&prefix),
            "Inrou transaction path remained after completion: {}",
            entry.path().display()
        );
    }
    Ok(())
}

fn create_inrou_bundle_archive_for_linux_test(
    _temp_dir: &Path,
    kernel_image: &Path,
    rootfs_image: &Path,
    initrd_image: Option<&Path>,
    bootstrap_overlay: &str,
) -> Result<Vec<u8>> {
    let kernel_image = fs::read(kernel_image)?;
    let rootfs_image = fs::read(rootfs_image)?;
    let initrd_image = match initrd_image {
        Some(path) => fs::read(path)?,
        None => b"initrd placeholder".to_vec(),
    };
    let files = [
        BundleArchiveFile::new("bin/sh", 0o755, b"#!/bin/sh\nexec /bin/sh \"$@\"\n"),
        BundleArchiveFile::new("inrou/aarch64/initrd.img", 0o644, initrd_image.as_slice()),
        BundleArchiveFile::new("inrou/aarch64/rootfs.ext4", 0o644, rootfs_image.as_slice()),
        BundleArchiveFile::new("inrou/aarch64/vmlinux", 0o644, kernel_image.as_slice()),
        BundleArchiveFile::new(
            "inrou/bootstrap-user-data.yml",
            0o644,
            bootstrap_overlay.as_bytes(),
        ),
        BundleArchiveFile::new("inrou/x86_64/initrd.img", 0o644, initrd_image.as_slice()),
        BundleArchiveFile::new("inrou/x86_64/rootfs.ext4", 0o644, rootfs_image.as_slice()),
        BundleArchiveFile::new("inrou/x86_64/vmlinux", 0o644, kernel_image.as_slice()),
    ];
    Ok(write_gzip_ustar(Vec::new(), &files)?)
}

fn smoke_required_env_path(name: &str) -> Result<PathBuf> {
    let value = std::env::var(name)
        .wrap_err_with(|| format!("missing required environment variable `{name}`"))?;
    let path = PathBuf::from(value);
    if !path.is_file() {
        eyre::bail!(
            "environment variable `{name}` must point to an existing file, got {}",
            path.display()
        );
    }
    Ok(path)
}

fn optional_smoke_env_path(name: &str) -> Result<Option<PathBuf>> {
    let path = std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from);
    if let Some(path) = path.as_ref()
        && !path.is_file()
    {
        eyre::bail!(
            "{name} must point to an existing file, got {}",
            path.display()
        );
    }
    Ok(path)
}

fn set_inrou_test_initrd_paths(bundle: &mut SoraDeploymentBundleV1, has_initrd: bool) {
    for (guest_isa, guest_image) in &mut bundle
        .container
        .inrou
        .as_mut()
        .expect("inrou manifest")
        .guest_images
    {
        guest_image.initrd_image_path = has_initrd.then(|| match guest_isa {
            SoraInrouGuestIsaV1::X8664 => "/inrou/x86_64/initrd.img".to_owned(),
            SoraInrouGuestIsaV1::Aarch64 => "/inrou/aarch64/initrd.img".to_owned(),
        });
    }
}

fn inrou_test_service_dir(
    temp_dir: &tempfile::TempDir,
    bundle: &SoraDeploymentBundleV1,
) -> PathBuf {
    temp_dir
        .path()
        .join("services")
        .join(sanitize_path_component(
            bundle.service.service_name.as_ref(),
        ))
        .join(sanitize_path_component(&bundle.service.service_version))
}

const INROU_HEALTH_SERVER_SCRIPT: &str = r#"cat >/tmp/inrou-health.py <<'PY'
import os
from http.server import BaseHTTPRequestHandler, HTTPServer

class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path != "/healthz":
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        body = b"ok\n"
        self.send_response(200)
        self.send_header("Content-Type", "text/plain; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_args):
        pass

HTTPServer(("0.0.0.0", int(os.environ["PORT"])), Handler).serve_forever()
PY
mkdir -p /var/lib/ton-indexer
printf 'booted\n' >/var/lib/ton-indexer/boot-marker
exec python3 /tmp/inrou-health.py
"#;

#[cfg(target_os = "linux")]
fn require_linux_kvm_smoke_prerequisites() -> Result<()> {
    if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {
        println!("Skipping: set IROHA_RUN_IGNORED=1 to exercise the Linux/KVM Inrou smoke test.");
        return Ok(());
    }
    if std::env::var("IROHA_INROU_LINUX_KVM").ok().as_deref() != Some("1") {
        println!(
            "Skipping: set IROHA_INROU_LINUX_KVM=1 plus explicit guest asset env vars to run the Linux/KVM Inrou smoke test."
        );
        return Ok(());
    }
    if !Path::new("/dev/kvm").exists() {
        eyre::bail!("/dev/kvm is required for the Linux/KVM Inrou smoke test");
    }
    if !Path::new("/dev/net/tun").exists() {
        eyre::bail!("/dev/net/tun is required for the Linux/KVM Inrou smoke test");
    }
    let uid = Command::new("id").arg("-u").output()?;
    if !uid.status.success() || String::from_utf8_lossy(&uid.stdout).trim() != "0" {
        eyre::bail!(
            "Linux/KVM Inrou smoke test must run as root so tap devices and firewall rules can be created"
        );
    }
    if !inrou_ip_forward_enabled()? {
        eyre::bail!("Linux/KVM Inrou smoke test requires /proc/sys/net/ipv4/ip_forward = 1");
    }
    let required_programs = [
        "firecracker",
        "ip",
        "iptables",
        "tar",
        "exportfs",
        "rpc.nfsd",
        "mount",
        "chown",
    ];
    for program in required_programs {
        if resolve_executable_on_path(program).is_none() {
            eyre::bail!("Linux/KVM Inrou smoke test requires `{program}` on PATH");
        }
    }
    if resolve_inrou_mke2fs_executable().is_none() {
        eyre::bail!("Linux/KVM Inrou smoke test requires `mke2fs` or `mkfs.ext4` on PATH");
    }
    Ok(())
}

fn require_portable_smoke_prerequisites() -> Result<()> {
    if std::env::var("IROHA_RUN_IGNORED").ok().as_deref() != Some("1") {
        println!("Skipping: set IROHA_RUN_IGNORED=1 to exercise the PortableVm Inrou smoke test.");
        return Ok(());
    }
    if std::env::var("IROHA_INROU_PORTABLE").ok().as_deref() != Some("1") {
        println!(
            "Skipping: set IROHA_INROU_PORTABLE=1 plus explicit guest asset env vars to run the PortableVm Inrou smoke test."
        );
        return Ok(());
    }
    let profile = portable_vm_guest_machine_profile(current_host_inrou_guest_isa());
    if resolve_executable_candidates(profile.emulator_candidates).is_none() {
        eyre::bail!(
            "PortableVm Inrou smoke test requires one of {:?} on PATH",
            profile.emulator_candidates
        );
    }
    for program in ["tar", "qemu-img"] {
        if resolve_executable_on_path(program).is_none() {
            eyre::bail!("PortableVm Inrou smoke test requires `{program}` on PATH");
        }
    }
    Ok(())
}

fn spawn_http_fixture(body: Vec<u8>) -> Result<(String, std::thread::JoinHandle<()>)> {
    spawn_http_fixture_with_content_type(body, "application/octet-stream".to_owned())
}

fn spawn_http_fixture_with_content_type(
    body: Vec<u8>,
    content_type: String,
) -> Result<(String, std::thread::JoinHandle<()>)> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut request = [0_u8; 1024];
            let _ = std::io::Read::read(&mut stream, &mut request);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: {content_type}\r\nConnection: close\r\n\r\n",
                body.len(),
            );
            let _ = std::io::Write::write_all(&mut stream, response.as_bytes());
            let _ = std::io::Write::write_all(&mut stream, &body);
        }
    });
    Ok((format!("http://{address}/fixture"), handle))
}

#[derive(Clone)]
struct RemoteManifestFixture {
    manifest_digest: ManifestDigest,
    manifest_root_cid: ManifestRootCid,
    chunk_digest_sha3_256: [u8; 32],
    por_root: [u8; 32],
    order_id: ReplicationOrderId,
    provider_id: [u8; 32],
    issued_epoch: u64,
    canonical_order: Vec<u8>,
    manifest_id_hex: String,
    manifest_response_body: Vec<u8>,
    plan_response_body: Vec<u8>,
    chunk_path: String,
    payload: Vec<u8>,
}

#[derive(Clone)]
struct HttpFixtureResponse {
    status_code: u16,
    content_type: &'static str,
    body: Vec<u8>,
    content_length_override: Option<u64>,
    extra_headers: Vec<(String, String)>,
}

impl HttpFixtureResponse {
    fn json(body: Vec<u8>) -> Self {
        Self {
            status_code: 200,
            content_type: "application/json",
            body,
            content_length_override: None,
            extra_headers: Vec::new(),
        }
    }

    fn binary(body: Vec<u8>) -> Self {
        Self {
            status_code: 200,
            content_type: "application/octet-stream",
            body,
            content_length_override: None,
            extra_headers: Vec::new(),
        }
    }

    fn head_ok(content_type: &'static str, content_length: u64) -> Self {
        Self {
            status_code: 200,
            content_type,
            body: Vec::new(),
            content_length_override: Some(content_length),
            extra_headers: Vec::new(),
        }
    }

    fn with_header(mut self, key: &str, value: &str) -> Self {
        self.extra_headers.push((key.to_owned(), value.to_owned()));
        self
    }

    fn text(status_code: u16, body: &str) -> Self {
        Self {
            status_code,
            content_type: "text/plain; charset=utf-8",
            body: body.as_bytes().to_vec(),
            content_length_override: None,
            extra_headers: Vec::new(),
        }
    }

    fn not_found() -> Self {
        Self {
            status_code: 404,
            content_type: "text/plain; charset=utf-8",
            body: b"not found".to_vec(),
            content_length_override: None,
            extra_headers: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CapturedHttpRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

struct HttpRouteFixture {
    base_url: String,
    stop_tx: mpsc::Sender<()>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for HttpRouteFixture {
    fn drop(&mut self) {
        let _ = self.stop_tx.send(());
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn fixed_chunker_handle() -> ChunkerProfileHandle {
    ChunkerProfileHandle {
        profile_id: 1,
        namespace: "sorafs".to_owned(),
        name: "sf1".to_owned(),
        semver: "1.0.0".to_owned(),
        multihash_code: BLAKE3_256_MULTIHASH_CODE,
    }
}

fn build_remote_manifest_fixture(
    payload: &[u8],
    provider_id: [u8; 32],
    order_seed: u8,
) -> Result<RemoteManifestFixture> {
    let (car_plan, manifest) = build_sorafs_manifest(payload)?;
    if car_plan.chunks.len() != 1 {
        eyre::bail!("remote hydration fixture payload must produce exactly one chunk");
    }
    let manifest_digest = ManifestDigest::from_manifest(&manifest)?;
    let manifest_root_cid = ManifestRootCid::try_from_slice(&manifest.root_cid)?;
    let manifest_id_hex = hex::encode(&manifest.root_cid);
    let chunk_profile_handle = format!(
        "{}.{}@{}",
        manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
    );
    let chunk_digest_hex = hex::encode(car_plan.chunks[0].digest);
    let stored_files = car_plan
        .files
        .iter()
        .map(|file| StorageStoredFileDto {
            path: file.path.clone(),
            offset: car_plan
                .chunks
                .get(file.first_chunk)
                .map_or(car_plan.content_length, |chunk| chunk.offset),
            size: file.size,
            first_chunk: u64::try_from(file.first_chunk).unwrap_or(u64::MAX),
            chunk_count: u64::try_from(file.chunk_count).unwrap_or(u64::MAX),
        })
        .collect::<Vec<_>>();
    let manifest_response = StorageManifestResponseDto {
        manifest_id_hex: manifest_id_hex.clone(),
        manifest_b64: sorafs_manifest::encode_manifest_v1_base64_canonical(&manifest)?,
        manifest_digest_hex: hex::encode(manifest_digest.as_bytes()),
        payload_digest_hex: hex::encode(car_plan.payload_digest.as_bytes()),
        content_length: car_plan.content_length,
        chunk_count: u64::try_from(car_plan.chunks.len()).unwrap_or(u64::MAX),
        chunk_profile_handle: chunk_profile_handle.clone(),
        stored_at_unix_secs: 1,
        files: stored_files,
    };
    let manifest_response_body = norito::json::to_vec(&manifest_response)?;
    let mut chunk_entry = norito::json::native::Map::new();
    chunk_entry.insert("chunk_index".into(), norito::json::Value::from(0_u64));
    chunk_entry.insert("offset".into(), norito::json::Value::from(0_u64));
    chunk_entry.insert(
        "length".into(),
        norito::json::Value::from(u64::from(car_plan.chunks[0].length)),
    );
    chunk_entry.insert(
        "digest_blake3".into(),
        norito::json::Value::from(chunk_digest_hex.clone()),
    );
    let mut plan = norito::json::native::Map::new();
    plan.insert(
        "chunk_count".into(),
        norito::json::Value::from(u64::try_from(car_plan.chunks.len()).unwrap_or(u64::MAX)),
    );
    plan.insert(
        "returned_chunk_count".into(),
        norito::json::Value::from(u64::try_from(car_plan.chunks.len()).unwrap_or(u64::MAX)),
    );
    plan.insert(
        "content_length".into(),
        norito::json::Value::from(car_plan.content_length),
    );
    plan.insert(
        "payload_digest_blake3".into(),
        norito::json::Value::from(hex::encode(car_plan.payload_digest.as_bytes())),
    );
    plan.insert(
        "chunk_profile_handle".into(),
        norito::json::Value::from(chunk_profile_handle),
    );
    plan.insert(
        "chunk_digest_count".into(),
        norito::json::Value::from(u64::try_from(car_plan.chunks.len()).unwrap_or(u64::MAX)),
    );
    plan.insert(
        "returned_chunk_digest_count".into(),
        norito::json::Value::from(u64::try_from(car_plan.chunks.len()).unwrap_or(u64::MAX)),
    );
    plan.insert(
        "chunk_digests_blake3".into(),
        norito::json::Value::Array(vec![norito::json::Value::from(chunk_digest_hex.clone())]),
    );
    plan.insert(
        "chunks".into(),
        norito::json::Value::Array(vec![norito::json::Value::Object(chunk_entry)]),
    );
    let files = car_plan
        .files
        .iter()
        .map(|file| {
            let mut entry = norito::json::native::Map::new();
            entry.insert(
                "path".into(),
                norito::json::Value::Array(
                    file.path
                        .iter()
                        .cloned()
                        .map(norito::json::Value::from)
                        .collect(),
                ),
            );
            entry.insert(
                "offset".into(),
                norito::json::Value::from(
                    car_plan
                        .chunks
                        .get(file.first_chunk)
                        .map_or(car_plan.content_length, |chunk| chunk.offset),
                ),
            );
            entry.insert("size".into(), norito::json::Value::from(file.size));
            entry.insert(
                "first_chunk".into(),
                norito::json::Value::from(u64::try_from(file.first_chunk).unwrap_or(u64::MAX)),
            );
            entry.insert(
                "chunk_count".into(),
                norito::json::Value::from(u64::try_from(file.chunk_count).unwrap_or(u64::MAX)),
            );
            norito::json::Value::Object(entry)
        })
        .collect::<Vec<_>>();
    plan.insert(
        "file_count".into(),
        norito::json::Value::from(u64::try_from(files.len()).unwrap_or(u64::MAX)),
    );
    plan.insert(
        "returned_file_count".into(),
        norito::json::Value::from(u64::try_from(files.len()).unwrap_or(u64::MAX)),
    );
    plan.insert("files".into(), norito::json::Value::Array(files));
    plan.insert("offset".into(), norito::json::Value::from(0_u64));
    plan.insert(
        "limit".into(),
        norito::json::Value::from(
            u64::try_from(SORACLOUD_REMOTE_HYDRATION_PAGE_LIMIT).unwrap_or(u64::MAX),
        ),
    );
    plan.insert("truncated_chunks".into(), norito::json::Value::from(false));
    plan.insert(
        "truncated_chunk_digests".into(),
        norito::json::Value::from(false),
    );
    plan.insert("truncated_files".into(), norito::json::Value::from(false));
    let mut plan_response = norito::json::native::Map::new();
    plan_response.insert(
        "manifest_id_hex".into(),
        norito::json::Value::from(manifest_id_hex.clone()),
    );
    plan_response.insert("plan".into(), norito::json::Value::Object(plan));
    let plan_response_body = norito::json::to_vec(&norito::json::Value::Object(plan_response))?;
    let order_id = ReplicationOrderId::new([order_seed; 32]);
    let canonical_order = norito::to_bytes(&ReplicationOrderV1 {
        version: sorafs_manifest::capacity::REPLICATION_ORDER_VERSION_V1,
        order_id: *order_id.as_bytes(),
        manifest_cid: manifest.root_cid.clone(),
        manifest_digest: *manifest_digest.as_bytes(),
        chunking_profile: fixed_chunker_handle().to_handle(),
        target_replicas: 1,
        assignments: vec![sorafs_manifest::capacity::ReplicationAssignmentV1 {
            provider_id,
            slice_gib: 1,
            lane: None,
        }],
        issued_at: u64::from(order_seed),
        deadline_at: u64::from(order_seed) + 600,
        sla: sorafs_manifest::capacity::ReplicationOrderSlaV1 {
            ingest_deadline_secs: 600,
            min_availability_percent_milli: 99_000,
            min_por_success_percent_milli: 98_000,
        },
        metadata: Vec::new(),
    })?;
    Ok(RemoteManifestFixture {
        manifest_digest,
        manifest_root_cid,
        chunk_digest_sha3_256: manifest.chunk_digest_sha3_256,
        por_root: manifest.por_root,
        order_id,
        provider_id,
        issued_epoch: u64::from(order_seed),
        canonical_order,
        manifest_id_hex: manifest_id_hex.clone(),
        manifest_response_body,
        plan_response_body,
        chunk_path: format!("/v1/sorafs/storage/chunk/{manifest_id_hex}/{chunk_digest_hex}"),
        payload: payload.to_vec(),
    })
}

fn remote_hydration_source_for_fixture(fixture: &RemoteManifestFixture) -> RemoteHydrationSource {
    RemoteHydrationSource {
        manifest_digest_hex: hex::encode(fixture.manifest_digest.as_bytes()),
        manifest_cid_hex: fixture.manifest_id_hex.clone(),
        chunker_handle: Some(fixed_chunker_handle().to_handle()),
        provider_ids: vec![fixture.provider_id],
    }
}

fn remote_manifest_response_for_fixture(
    fixture: &RemoteManifestFixture,
) -> Result<StorageManifestResponseDto> {
    Ok(norito::json::from_slice(&fixture.manifest_response_body)?)
}

fn verified_remote_hydration_fixture(
    fixture: &RemoteManifestFixture,
) -> Result<(VerifiedRemoteManifest, RemoteHydrationPlan)> {
    let source = remote_hydration_source_for_fixture(fixture);
    let manifest = validate_remote_manifest_response(
        &source,
        remote_manifest_response_for_fixture(fixture)?,
        u64::try_from(fixture.payload.len())?,
    )?;
    let page = parse_remote_hydration_plan_page(
        &fixture.manifest_id_hex,
        &fixture.plan_response_body,
        16,
    )?;
    let plan = RemoteHydrationPlan {
        manifest_id_hex: fixture.manifest_id_hex.clone(),
        chunker_handle: page.chunker_handle,
        content_length: page.content_length,
        payload_digest: page.payload_digest,
        chunks: page.chunks,
        files: page.files,
    };
    Ok((manifest, plan))
}

fn mutate_remote_plan_fixture(
    fixture: &RemoteManifestFixture,
    mutate: impl FnOnce(&mut norito::json::native::Map),
) -> Result<Vec<u8>> {
    let mut value: norito::json::Value = norito::json::from_slice(&fixture.plan_response_body)?;
    let plan = value
        .as_object_mut()
        .and_then(|root| root.get_mut("plan"))
        .and_then(norito::json::Value::as_object_mut)
        .ok_or_else(|| eyre::eyre!("fixture plan response must contain a plan object"))?;
    mutate(plan);
    Ok(norito::json::to_vec(&value)?)
}

fn hydrated_file(path: &[&str], offset: u64, size: u64) -> SorafsHydratedFileLayout {
    SorafsHydratedFileLayout {
        path: path
            .iter()
            .map(|component| (*component).to_owned())
            .collect(),
        offset,
        size,
    }
}

fn assert_report_contains(error: eyre::Report, expected: &str) {
    let rendered = format!("{error:#}");
    assert!(
        rendered.contains(expected),
        "expected error containing `{expected}`, got `{rendered}`"
    );
}

#[test]
fn remote_hydration_hex_32_accepts_only_canonical_lowercase() {
    let canonical = "ab".repeat(32);
    assert_eq!(
        parse_canonical_remote_hex_32(&canonical, "fixture digest").expect("canonical digest"),
        [0xAB; 32]
    );

    for invalid in [
        canonical.to_ascii_uppercase(),
        "ab".repeat(31),
        "ab".repeat(33),
        "gg".repeat(32),
    ] {
        assert!(
            parse_canonical_remote_hex_32(&invalid, "fixture digest").is_err(),
            "invalid digest spelling was accepted: {invalid}"
        );
    }
}

#[test]
fn remote_hydration_manifest_response_rejects_substituted_commitments() -> Result<()> {
    let fixture = build_remote_manifest_fixture(b"manifest-response-binding", [0x31; 32], 31)?;
    let source = remote_hydration_source_for_fixture(&fixture);
    validate_remote_manifest_response(
        &source,
        remote_manifest_response_for_fixture(&fixture)?,
        1_024,
    )?;
    let bounded_response = remote_manifest_response_for_fixture(&fixture)?;
    assert_report_contains(
        validate_remote_manifest_response(
            &source,
            bounded_response.clone(),
            bounded_response.content_length.saturating_sub(1),
        )
        .expect_err("remote manifest beyond the configured hydration budget must fail"),
        "content length is zero, inconsistent, or exceeds",
    );

    let mut noncanonical_base64 = remote_manifest_response_for_fixture(&fixture)?;
    noncanonical_base64.manifest_b64.push('\n');
    assert_report_contains(
        validate_remote_manifest_response(&source, noncanonical_base64, 1_024)
            .expect_err("noncanonical manifest base64 must fail"),
        "decode exact canonical remote manifest payload",
    );

    let mut substituted_root = remote_manifest_response_for_fixture(&fixture)?;
    let mut manifest =
        sorafs_manifest::decode_manifest_v1_base64_canonical(&substituted_root.manifest_b64)?;
    manifest.root_cid[4] ^= 0x01;
    substituted_root.manifest_b64 =
        sorafs_manifest::encode_manifest_v1_base64_canonical(&manifest)?;
    assert_report_contains(
        validate_remote_manifest_response(&source, substituted_root, 1_024)
            .expect_err("substituted manifest root must fail"),
        "root CID does not match committed ledger state",
    );

    let mut substituted_digest = remote_manifest_response_for_fixture(&fixture)?;
    substituted_digest.manifest_digest_hex = "11".repeat(32);
    assert_report_contains(
        validate_remote_manifest_response(&source, substituted_digest, 1_024)
            .expect_err("substituted manifest digest must fail"),
        "manifest digest does not match committed ledger state",
    );

    let mut substituted_content_length = remote_manifest_response_for_fixture(&fixture)?;
    substituted_content_length.content_length =
        substituted_content_length.content_length.saturating_add(1);
    assert_report_contains(
        validate_remote_manifest_response(&source, substituted_content_length, 1_024)
            .expect_err("substituted manifest content length must fail"),
        "content length is zero, inconsistent, or exceeds",
    );

    let mut substituted_profile = remote_manifest_response_for_fixture(&fixture)?;
    substituted_profile
        .chunk_profile_handle
        .push_str(".substituted");
    assert_report_contains(
        validate_remote_manifest_response(&source, substituted_profile, 1_024)
            .expect_err("substituted manifest profile must fail"),
        "chunk profile does not match",
    );
    Ok(())
}

#[test]
fn remote_hydration_plan_page_rejects_inconsistent_counts_flags_indices_and_digests() -> Result<()>
{
    let fixture = build_remote_manifest_fixture(b"plan-page-binding", [0x32; 32], 32)?;
    parse_remote_hydration_plan_page(&fixture.manifest_id_hex, &fixture.plan_response_body, 16)?;

    let inconsistent_count = mutate_remote_plan_fixture(&fixture, |plan| {
        plan.insert(
            "returned_chunk_count".into(),
            norito::json::Value::from(0_u64),
        );
    })?;
    assert_report_contains(
        parse_remote_hydration_plan_page(&fixture.manifest_id_hex, &inconsistent_count, 16)
            .expect_err("inconsistent returned count must fail"),
        "returned counts do not match page arrays",
    );

    let inconsistent_flags = mutate_remote_plan_fixture(&fixture, |plan| {
        plan.insert("truncated_chunks".into(), norito::json::Value::from(true));
        plan.insert(
            "truncated_chunk_digests".into(),
            norito::json::Value::from(true),
        );
    })?;
    assert_report_contains(
        parse_remote_hydration_plan_page(&fixture.manifest_id_hex, &inconsistent_flags, 16)
            .expect_err("inconsistent pagination flags must fail"),
        "pagination flags or counts are inconsistent",
    );

    let inconsistent_index = mutate_remote_plan_fixture(&fixture, |plan| {
        plan.get_mut("chunks")
            .and_then(norito::json::Value::as_array_mut)
            .and_then(|chunks| chunks.first_mut())
            .and_then(norito::json::Value::as_object_mut)
            .expect("fixture chunk entry")
            .insert("chunk_index".into(), norito::json::Value::from(1_u64));
    })?;
    assert_report_contains(
        parse_remote_hydration_plan_page(&fixture.manifest_id_hex, &inconsistent_index, 16)
            .expect_err("noncontiguous chunk index must fail"),
        "chunk page is not contiguous",
    );

    let inconsistent_digest = mutate_remote_plan_fixture(&fixture, |plan| {
        let listed_digest = plan
            .get_mut("chunk_digests_blake3")
            .and_then(norito::json::Value::as_array_mut)
            .and_then(|digests| digests.first_mut())
            .expect("fixture listed chunk digest");
        *listed_digest = norito::json::Value::from("77".repeat(32));
    })?;
    assert_report_contains(
        parse_remote_hydration_plan_page(&fixture.manifest_id_hex, &inconsistent_digest, 16)
            .expect_err("inconsistent chunk digest arrays must fail"),
        "chunk digest arrays disagree",
    );
    Ok(())
}

#[test]
fn remote_hydration_payload_verifier_rejects_payload_car_and_por_substitution() -> Result<()> {
    let fixture = build_remote_manifest_fixture(b"payload-car-por-binding", [0x33; 32], 33)?;
    let (manifest, plan) = verified_remote_hydration_fixture(&fixture)?;
    verify_remote_hydration_payload(&fixture.payload, &plan, &manifest)?;

    let mut substituted_payload = fixture.payload.clone();
    substituted_payload[0] ^= 0x01;
    assert_report_contains(
        verify_remote_hydration_payload(&substituted_payload, &plan, &manifest)
            .expect_err("substituted payload must fail"),
        "payload does not match the authenticated plan",
    );

    let mut substituted_car = manifest.clone();
    substituted_car.manifest.car_digest[0] ^= 0x01;
    assert_report_contains(
        verify_remote_hydration_payload(&fixture.payload, &plan, &substituted_car)
            .expect_err("substituted CAR commitment must fail"),
        "payload does not match canonical CAR manifest fields",
    );

    let mut substituted_por = manifest;
    substituted_por.manifest.por_root[0] ^= 0x01;
    assert_report_contains(
        verify_remote_hydration_payload(&fixture.payload, &plan, &substituted_por)
            .expect_err("substituted PoR commitment must fail"),
        "payload does not match canonical CAR manifest fields",
    );
    Ok(())
}

#[test]
fn remote_hydration_rejects_equal_size_file_offset_swap() -> Result<()> {
    let (car_plan, payload) = CarBuildPlan::from_files(vec![
        FileEntry {
            path: vec!["a.bin".to_owned()],
            data: b"aaaa".to_vec(),
        },
        FileEntry {
            path: vec!["b.bin".to_owned()],
            data: b"bbbb".to_vec(),
        },
    ])?;
    let manifest = build_sorafs_manifest_from_plan(&car_plan, &payload)?;
    let manifest_digest = ManifestDigest::from_manifest(&manifest)?;
    let manifest_id_hex = hex::encode(&manifest.root_cid);
    let chunker_handle = format!(
        "{}.{}@{}",
        manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
    );
    let verified_manifest = VerifiedRemoteManifest {
        manifest,
        manifest_id_hex: manifest_id_hex.clone(),
        manifest_digest: *manifest_digest.as_bytes(),
        payload_digest: *car_plan.payload_digest.as_bytes(),
        chunk_count: car_plan.chunks.len(),
        chunker_handle: chunker_handle.clone(),
    };
    let mut offset = 0_u64;
    let mut plan = RemoteHydrationPlan {
        manifest_id_hex,
        chunker_handle,
        content_length: car_plan.content_length,
        payload_digest: *car_plan.payload_digest.as_bytes(),
        chunks: car_plan
            .chunks
            .iter()
            .enumerate()
            .map(|(index, chunk)| RemoteHydrationChunk {
                index,
                offset: chunk.offset,
                length: chunk.length,
                digest: chunk.digest,
            })
            .collect(),
        files: car_plan
            .files
            .iter()
            .map(|file| {
                let remote = RemoteHydrationFile {
                    path: file.path.clone(),
                    offset,
                    size: file.size,
                    first_chunk: file.first_chunk,
                    chunk_count: file.chunk_count,
                };
                offset += file.size;
                remote
            })
            .collect(),
    };
    verify_remote_hydration_payload(&payload, &plan, &verified_manifest)?;

    let mut substituted_path = plan.clone();
    substituted_path.files[0].path = vec!["aa.bin".to_owned()];
    assert!(
        verify_remote_hydration_payload(&payload, &substituted_path, &verified_manifest).is_err(),
        "substituted canonical file path must fail"
    );

    let mut substituted_size = plan.clone();
    substituted_size.files[0].size -= 1;
    substituted_size.files[1].size += 1;
    assert!(
        verify_remote_hydration_payload(&payload, &substituted_size, &verified_manifest).is_err(),
        "substituted canonical file sizes must fail"
    );

    let mut substituted_first_chunk = plan.clone();
    substituted_first_chunk.files[0].first_chunk += 1;
    assert!(
        verify_remote_hydration_payload(&payload, &substituted_first_chunk, &verified_manifest)
            .is_err(),
        "substituted canonical first chunk must fail"
    );

    let mut substituted_chunk_count = plan.clone();
    substituted_chunk_count.files[0].chunk_count = 0;
    assert!(
        verify_remote_hydration_payload(&payload, &substituted_chunk_count, &verified_manifest)
            .is_err(),
        "substituted canonical chunk count must fail"
    );

    let (first, remaining) = plan.files.split_at_mut(1);
    std::mem::swap(&mut first[0].offset, &mut remaining[0].offset);
    assert_eq!(first[0].size, remaining[0].size);
    assert_report_contains(
        verify_remote_hydration_payload(&payload, &plan, &verified_manifest)
            .expect_err("equal-size file offset swap must fail"),
        "does not match canonical CAR layout offset",
    );
    Ok(())
}
