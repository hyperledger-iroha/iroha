fn encode_replication_order_bytes(
    order_id: &ReplicationOrderId,
    manifest_digest: &ManifestDigest,
    manifest_root_cid: &ManifestRootCid,
    issued_epoch: u64,
    deadline_epoch: u64,
) -> Vec<u8> {
    let id_bytes = *order_id.as_bytes();
    let providers = vec![[id_bytes[0]; 32], [id_bytes[0].wrapping_add(1); 32]];
    encode_replication_order_bytes_with_providers(
        order_id,
        manifest_digest,
        manifest_root_cid.as_bytes(),
        providers,
        issued_epoch,
        deadline_epoch,
    )
}

fn fresh_alias_proof_bytes_for_test(alias: &str) -> Vec<u8> {
    let now = crate::sorafs::unix_now_secs();
    let generated_at_unix = now.saturating_sub(30);
    let expires_at_unix = now.saturating_add(3_600);
    let binding = AliasBindingV1 {
        alias: alias.to_owned(),
        manifest_cid: vec![0x42; 32],
        bound_at: generated_at_unix,
        expiry_epoch: expires_at_unix,
    };
    let merkle_path = Vec::new();
    let registry_root = alias_merkle_root(&binding, &merkle_path).expect("alias merkle root");
    let mut bundle = AliasProofBundleV1 {
        binding,
        registry_root,
        registry_height: 1,
        generated_at_unix,
        expires_at_unix,
        merkle_path,
        council_signatures: Vec::new(),
    };
    let message = alias_proof_signature_digest(&bundle);
    let keypair = checked_test_keypair(0x28);
    let signature = checked_test_signature(keypair.private_key(), message.as_ref());
    let mut signer = [0_u8; 32];
    signer.copy_from_slice(
        keypair
            .public_key()
            .try_to_bytes()
            .expect("fixture public key must be valid")
            .1,
    );
    bundle.council_signatures.push(CouncilSignature {
        signer,
        signature: signature.payload().to_vec(),
    });
    norito::to_bytes(&bundle).expect("encode fresh alias proof bundle")
}

fn seed_registry_manifest_for_gateway(state: &State, manifest: &ManifestV1, provider_id: [u8; 32]) {
    let mut block = state.block(default_block_header());
    let mut tx = block.transaction();

    let manifest_digest = ManifestDigest::new(
        manifest
            .digest()
            .expect("compute manifest digest for registry seed")
            .into(),
    );
    let manifest_root_cid = ManifestRootCid::try_from_slice(&manifest.root_cid)
        .expect("gateway fixture manifest root CID must be canonical");
    let issuer = test_account();
    let policy = registry_policy_for_manifest(manifest);
    let content_length = manifest.content_length;
    let amount = pin_fixture_fee(state, &policy, content_length);
    let mut manifest_record = PinManifestRecord::new(
        manifest_digest.clone(),
        manifest_root_cid.clone(),
        default_chunker_handle(),
        manifest.chunk_digest_sha3_256,
        manifest.por_root,
        content_length,
        policy,
        issuer.clone(),
        5,
        None,
        None,
        Metadata::default(),
    );
    record_pin_fixture_fee_payment(state, &mut manifest_record, issuer.clone(), amount);
    manifest_record.approve(7, None);
    tx.world_mut_for_testing()
        .pin_manifests_mut_for_testing()
        .insert(manifest_digest.clone(), manifest_record);

    let order_id = ReplicationOrderId::new([0x51; 32]);
    tx.world_mut_for_testing()
        .replication_orders_mut_for_testing()
        .insert(
            order_id,
            ReplicationOrderRecord {
                order_id,
                manifest_digest: manifest_digest.clone(),
                manifest_root_cid,
                issued_by: issuer.clone(),
                issued_epoch: 8,
                deadline_epoch: 24,
                canonical_order: encode_replication_order_bytes_with_providers(
                    &order_id,
                    &manifest_digest,
                    &manifest.root_cid,
                    vec![provider_id],
                    8,
                    24,
                ),
                assignment_revision: 1,
                provider_completions: vec![provider_ingest_completion(provider_id, issuer, 9)],
                status: ReplicationOrderStatus::Completed(9),
            },
        );

    tx.apply();
    block.commit().expect("commit registry seed block");
}

fn make_state() -> State {
    let kura = Kura::blank_kura_for_testing();
    let query = LiveQueryStore::start_test();
    State::new_for_testing(World::new(), kura, query)
}

fn default_block_header() -> BlockHeader {
    static TEST_BLOCK_HEIGHT: AtomicU64 = AtomicU64::new(1);
    let height = TEST_BLOCK_HEIGHT.fetch_add(1, Ordering::Relaxed);
    BlockHeader::new(
        std::num::NonZeroU64::new(height).expect("test block height is non-zero"),
        None,
        None,
        None,
        0,
        0,
    )
}

fn default_chunker_handle() -> ChunkerProfileHandle {
    let descriptor = chunker_registry::default_descriptor();
    ChunkerProfileHandle {
        profile_id: descriptor.id.0,
        namespace: descriptor.namespace.to_owned(),
        name: descriptor.name.to_owned(),
        semver: descriptor.semver.to_owned(),
        multihash_code: descriptor.multihash_code,
    }
}

fn chunker_handle_for_manifest(manifest: &ManifestV1) -> ChunkerProfileHandle {
    ChunkerProfileHandle {
        profile_id: manifest.chunking.profile_id.0,
        namespace: manifest.chunking.namespace.clone(),
        name: manifest.chunking.name.clone(),
        semver: manifest.chunking.semver.clone(),
        multihash_code: manifest.chunking.multihash_code,
    }
}

fn registry_policy_for_manifest(manifest: &ManifestV1) -> RegistryPinPolicy {
    RegistryPinPolicy {
        min_replicas: manifest.pin_policy.min_replicas,
        storage_class: dm_storage_class_from_manifest(manifest.pin_policy.storage_class),
        retention_epoch: manifest.pin_policy.retention_epoch,
    }
}

fn test_governance_proofs() -> sorafs_manifest::GovernanceProofs {
    sorafs_manifest::GovernanceProofs {
        council_signatures: vec![CouncilSignature {
            signer: [0x11; 32],
            signature: vec![0x22; 64],
        }],
    }
}

fn plan_for_pin_payload(manifest: &ManifestV1, payload: &[u8]) -> CarBuildPlan {
    let profile = chunk_profile_for_manifest(manifest).expect("registered chunk profile");
    CarBuildPlan::single_file_with_profile(payload, profile).expect("pin payload plan")
}

fn seed_paid_pin_record_for_plan_with_mutation(
    state: &SharedAppState,
    manifest: &ManifestV1,
    plan: &CarBuildPlan,
    mutate: impl FnOnce(&mut PinManifestRecord),
) {
    let mut block = state.state.block(default_block_header());
    let mut tx = block.transaction();
    let manifest_digest = ManifestDigest::new(
        manifest
            .digest()
            .expect("compute manifest digest for paid pin seed")
            .into(),
    );
    let manifest_root_cid = ManifestRootCid::try_from_slice(&manifest.root_cid)
        .expect("paid pin fixture manifest root CID must be canonical");
    let policy = registry_policy_for_manifest(manifest);
    let amount = pin_fixture_fee(&state.state, &policy, plan.content_length);
    let mut manifest_record = PinManifestRecord::new(
        manifest_digest.clone(),
        manifest_root_cid,
        chunker_handle_for_manifest(manifest),
        compute_chunk_plan_digest_sha3(&plan.chunks),
        manifest.por_root,
        plan.content_length,
        policy,
        test_account(),
        5,
        None,
        None,
        Metadata::default(),
    );
    record_pin_fixture_fee_payment(&state.state, &mut manifest_record, test_account(), amount);
    manifest_record.approve(5, None);
    mutate(&mut manifest_record);
    tx.world_mut_for_testing()
        .pin_manifests_mut_for_testing()
        .insert(manifest_digest, manifest_record);
    tx.apply();
    block.commit().expect("commit paid pin seed block");
}

fn seed_paid_pin_record_for_plan(
    state: &SharedAppState,
    manifest: &ManifestV1,
    plan: &CarBuildPlan,
) {
    seed_paid_pin_record_for_plan_with_mutation(state, manifest, plan, |_| {});
}

fn seed_paid_pin_record_for_payload(
    state: &SharedAppState,
    manifest: &ManifestV1,
    payload: &[u8],
) -> CarBuildPlan {
    let plan = plan_for_pin_payload(manifest, payload);
    seed_paid_pin_record_for_plan(state, manifest, &plan);
    plan
}

fn paid_pin_record_for_manifest(
    state: &SharedAppState,
    manifest: &ManifestV1,
) -> PinManifestRecord {
    let digest = ManifestDigest::new(
        manifest
            .digest()
            .expect("compute manifest digest for paid pin record lookup")
            .into(),
    );
    state
        .state
        .view()
        .world()
        .pin_manifests()
        .get(&digest)
        .cloned()
        .expect("paid pin record should be seeded")
}

fn signed_manifest_envelope_b64(record: &PinManifestRecord, seed: u8) -> String {
    let keypair = checked_test_keypair(seed);
    let signature = checked_test_signature(keypair.private_key(), record.digest.as_bytes());
    let mut sig_entry = Map::new();
    sig_entry.insert("algorithm".into(), Value::from("ed25519"));
    sig_entry.insert(
        "signer".into(),
        Value::from(hex::encode(
            keypair
                .public_key()
                .try_to_bytes()
                .expect("fixture public key must be valid")
                .1,
        )),
    );
    sig_entry.insert(
        "signature".into(),
        Value::from(hex::encode(signature.payload())),
    );

    let mut envelope = Map::new();
    envelope.insert(
        "manifest_blake3".into(),
        Value::from(hex::encode(record.digest.as_bytes())),
    );
    envelope.insert(
        "chunk_digest_sha3_256".into(),
        Value::from(hex::encode(record.chunk_digest_sha3_256)),
    );
    envelope.insert("profile".into(), Value::from(record.chunker.to_handle()));
    envelope.insert(
        "signatures".into(),
        Value::Array(vec![Value::Object(sig_entry)]),
    );
    BASE64_STANDARD.encode(norito::json::to_vec(&Value::Object(envelope)).expect("json"))
}

fn test_account() -> AccountId {
    let public_key: PublicKey =
        "ed0120BDF918243253B1E731FA096194C8928DA37C4D3226F97EEBD18CF5523D758D6C"
            .parse()
            .expect("public key");
    AccountId::new(public_key)
}

#[test]
fn advert_to_json_includes_range_budget_and_hints() {
    let range_payload = ProviderCapabilityRangeV1 {
        max_chunk_span: 32,
        min_granularity: 8,
        supports_sparse_offsets: true,
        requires_alignment: false,
        supports_merkle_proof: true,
    }
    .to_bytes()
    .expect("encode range capability");

    let advert = ProviderAdvertV1 {
        version: PROVIDER_ADVERT_VERSION_V1,
        issued_at: 42,
        expires_at: 99,
        body: ProviderAdvertBodyV1 {
            provider_id: [0x11; 32],
            profile_id: "sorafs.sf1@1.0.0".to_owned(),
            profile_aliases: Some(vec!["sorafs.sf1@1.0.0".to_owned()]),
            stake: StakePointer {
                pool_id: [0x22; 32],
                stake_amount: "123".parse().expect("canonical XOR stake"),
            },
            qos: QosHints {
                availability: AvailabilityTier::Hot,
                max_retrieval_latency_ms: 1_000,
                max_concurrent_streams: 10,
            },
            capabilities: vec![
                CapabilityTlv {
                    cap_type: CapabilityType::ToriiGateway,
                    payload: Vec::new(),
                },
                CapabilityTlv {
                    cap_type: CapabilityType::ChunkRangeFetch,
                    payload: range_payload,
                },
            ],
            endpoints: vec![AdvertEndpoint {
                kind: EndpointKind::Torii,
                host_pattern: "torii.example.com".to_owned(),
                metadata: Vec::new(),
            }],
            rendezvous_topics: vec![RendezvousTopic {
                topic: "sorafs.sf1.primary".to_owned(),
                region: "global".to_owned(),
            }],
            path_policy: PathDiversityPolicy {
                min_guard_weight: 5,
                max_same_asn_per_path: 1,
                max_same_pool_per_path: 1,
            },
            notes: None,
            stream_budget: Some(StreamBudgetV1 {
                max_in_flight: 4,
                max_bytes_per_sec: 5_000_000,
                burst_bytes: Some(2_500_000),
            }),
            transport_hints: Some(vec![TransportHintV1 {
                protocol: TransportProtocol::ToriiHttpRange,
                priority: 0,
            }]),
        },
        signature: AdvertSignature {
            algorithm: SignatureAlgorithm::Ed25519,
            public_key: vec![0u8; 32],
            signature: vec![0u8; 64],
        },
        signature_strict: true,
        allow_unknown_capabilities: false,
    };

    let json = advert_to_json(
        &[0xAA; 32],
        &advert,
        &[
            CapabilityType::ToriiGateway,
            CapabilityType::ChunkRangeFetch,
        ],
        &[AdvertWarning::MissingTransportHints],
    )
    .expect("advert serialises");

    let obj = json.as_object().expect("top-level object");
    let stream_budget = obj
        .get("stream_budget")
        .json_object()
        .expect("stream_budget object");
    assert_eq!(stream_budget.get("max_in_flight").json_u64(), Some(4));
    assert_map_u64(&stream_budget, "max_bytes_per_sec", 5_000_000);
    assert_eq!(stream_budget.get("burst_bytes").json_u64(), Some(2_500_000));

    let transport_hints = obj
        .get("transport_hints")
        .json_array()
        .expect("transport_hints array");
    assert_eq!(transport_hints.len(), 1);
    let hint = transport_hints[0]
        .as_object()
        .expect("transport hint object");
    assert_eq!(hint.get("protocol").json_str(), Some("torii_http_range"));
    assert_eq!(hint.get("priority").json_u64(), Some(0));

    let capabilities = obj
        .get("capabilities")
        .json_array()
        .expect("capabilities array");
    let range_cap = capabilities
        .iter()
        .find_map(|cap| {
            let cap_obj = cap.as_object()?;
            (cap_obj.get("type").json_str() == Some("chunk_range_fetch")).then_some(cap_obj)
        })
        .expect("range capability present");
    let range_obj = range_cap
        .get("range")
        .json_object()
        .expect("range metadata present");
    assert_eq!(range_obj.get("max_chunk_span").json_u64(), Some(32));
    assert_eq!(range_obj.get("min_granularity").json_u64(), Some(8));
}
use tokio::sync::RwLock;

const TEST_QUARANTINE_KEY_PROVIDER_HANDLE: &str = "kms://moderation/quarantine/primary";
const TEST_QUARANTINE_KEY_PROVIDER_QUALIFICATION: ModerationQuarantineKeyProviderQualificationV1 =
    ModerationQuarantineKeyProviderQualificationV1::new(1, [0x51; 32]);

fn torii_test_quarantine_key_provider_config()
-> iroha_config::parameters::actual::SorafsModerationQuarantineKeyProviderBinding {
    iroha_config::parameters::actual::SorafsModerationQuarantineKeyProviderBinding {
        handle: TEST_QUARANTINE_KEY_PROVIDER_HANDLE.to_owned(),
        revision: TEST_QUARANTINE_KEY_PROVIDER_QUALIFICATION.revision(),
        policy_digest: TEST_QUARANTINE_KEY_PROVIDER_QUALIFICATION.policy_digest(),
    }
}

#[derive(Debug)]
struct ToriiTestQuarantineKeyWrapper {
    key_id: String,
    key: [u8; 32],
}

impl ToriiTestQuarantineKeyWrapper {
    fn nonce(&self, context_digest: [u8; 32]) -> [u8; 12] {
        let mut hasher = blake3::Hasher::new_keyed(&self.key);
        hasher.update(b"sorafs.torii.test-quarantine-wrapper.nonce.v1");
        hasher.update(self.key_id.as_bytes());
        hasher.update(&context_digest);
        let mut nonce = [0_u8; 12];
        nonce.copy_from_slice(&hasher.finalize().as_bytes()[..12]);
        nonce
    }
}

impl ModerationQuarantineKeyWrapper for ToriiTestQuarantineKeyWrapper {
    fn provider_handle(&self) -> &str {
        TEST_QUARANTINE_KEY_PROVIDER_HANDLE
    }

    fn qualification(
        &self,
    ) -> Result<
        ModerationQuarantineKeyProviderQualificationV1,
        ModerationQuarantineKeyProviderReadinessErrorV1,
    > {
        Ok(TEST_QUARANTINE_KEY_PROVIDER_QUALIFICATION)
    }

    fn active_key_id(&self) -> &str {
        &self.key_id
    }

    fn wrap_dek(
        &self,
        context_digest: [u8; 32],
        dek: &[u8; 32],
    ) -> Result<Vec<u8>, ModerationQuarantineKeyOperationErrorV1> {
        use iroha_crypto::encryption::{ChaCha20Poly1305, SymmetricEncryptor};

        SymmetricEncryptor::<ChaCha20Poly1305>::new_with_key(self.key)
            .map_err(|error| {
                ModerationQuarantineKeyOperationErrorV1::Rejected
                    .after_scrubbing_provider_diagnostic(error.to_string())
            })?
            .encrypt(
                self.nonce(context_digest).as_slice(),
                context_digest.as_slice(),
                dek.as_slice(),
            )
            .map_err(|error| {
                ModerationQuarantineKeyOperationErrorV1::Rejected
                    .after_scrubbing_provider_diagnostic(error.to_string())
            })
    }

    fn unwrap_dek(
        &self,
        key_id: &str,
        context_digest: [u8; 32],
        wrapped_dek: &[u8],
    ) -> Result<[u8; 32], ModerationQuarantineKeyOperationErrorV1> {
        use iroha_crypto::encryption::{ChaCha20Poly1305, SymmetricEncryptor};

        if key_id != self.key_id {
            return Err(ModerationQuarantineKeyOperationErrorV1::StaleOrRevoked);
        }
        SymmetricEncryptor::<ChaCha20Poly1305>::new_with_key(self.key)
            .map_err(|error| {
                ModerationQuarantineKeyOperationErrorV1::Rejected
                    .after_scrubbing_provider_diagnostic(error.to_string())
            })?
            .decrypt(
                self.nonce(context_digest).as_slice(),
                context_digest.as_slice(),
                wrapped_dek,
            )
            .map_err(|error| {
                ModerationQuarantineKeyOperationErrorV1::Rejected
                    .after_scrubbing_provider_diagnostic(error.to_string())
            })?
            .try_into()
            .map_err(|_| ModerationQuarantineKeyOperationErrorV1::Rejected)
    }
}

fn torii_test_quarantine_key_wrapper() -> Arc<dyn ModerationQuarantineKeyWrapper> {
    Arc::new(ToriiTestQuarantineKeyWrapper {
        key_id: "kms:test/torii-quarantine-v1".to_owned(),
        key: [0xA6; 32],
    })
}

fn sorafs_node_with_temp_storage() -> (sorafs_node::NodeHandle, TempDir) {
    sorafs_node_with_temp_storage_policy(false)
}

fn sorafs_node_with_temp_storage_and_repair() -> (sorafs_node::NodeHandle, TempDir) {
    sorafs_node_with_temp_storage_policy(true)
}

fn sorafs_node_without_storage_with_repair() -> (sorafs_node::NodeHandle, TempDir) {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let cfg = StorageConfig::builder()
        .enabled(false)
        .data_dir(temp_dir.path().join("storage"))
        .build();
    let repair_config =
        sorafs_node::config::RepairConfig::from(&iroha_config::parameters::actual::SorafsRepair {
            enabled: true,
            ..Default::default()
        });
    let node = sorafs_node::NodeHandle::try_new_with_policies(
        cfg,
        repair_config,
        sorafs_node::config::GcConfig::default(),
    )
    .expect("initialise repair-capable test node without local storage");
    (node, temp_dir)
}

fn sorafs_node_with_temp_storage_policy(
    repair_enabled: bool,
) -> (sorafs_node::NodeHandle, TempDir) {
    let temp_dir = tempfile::tempdir().expect("create temp dir");
    let temp_root = fs::canonicalize(temp_dir.path()).expect("canonicalize temp root");
    let (manifest, policy, _, anchors) = moderation_screening_test_material();
    let authority_bundle = sorafs_node::ModerationScreeningAuthorityBundleV1 {
        version: sorafs_node::MODERATION_SCREENING_AUTHORITY_BUNDLE_VERSION_V1,
        manifest,
        policy,
        governance_trust_anchors: anchors.into_iter().collect(),
        minimum_governance_quorum: 1,
    };
    let authority_bundle_bytes =
        norito::to_bytes(&authority_bundle).expect("encode screening authority bundle");
    let authority_bundle_path = temp_root.join("moderation-screening-authority.to");
    fs::write(&authority_bundle_path, &authority_bundle_bytes)
        .expect("write screening authority bundle");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        fs::set_permissions(&authority_bundle_path, fs::Permissions::from_mode(0o600))
            .expect("secure screening authority bundle permissions");
    }
    let cfg = StorageConfig::builder()
        .enabled(true)
        .data_dir(temp_root.join("storage"))
        .moderation_screening_enabled(true)
        .moderation_screening_authority_bundle_path(Some(authority_bundle_path))
        .moderation_screening_authority_bundle_digest(Some(
            *blake3::hash(&authority_bundle_bytes).as_bytes(),
        ))
        .moderation_quarantine_key_provider(Some(torii_test_quarantine_key_provider_config()))
        .build();
    let repair_config =
        sorafs_node::config::RepairConfig::from(&iroha_config::parameters::actual::SorafsRepair {
            enabled: repair_enabled,
            ..Default::default()
        });
    let node = sorafs_node::NodeHandle::try_new_with_policies_and_quarantine_key_wrapper(
        cfg,
        repair_config,
        sorafs_node::config::GcConfig::default(),
        torii_test_quarantine_key_wrapper(),
    )
    .expect("initialise test node with quarantine key wrapper");
    (node, temp_dir)
}

fn workspace_fixture(path: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join(path)
}

fn load_fixture_json<T>(path: &str) -> T
where
    T: norito::json::JsonDeserialize,
{
    let bytes = fs::read(workspace_fixture(path)).expect("read fixture");
    norito::json::from_slice(&bytes).expect("decode fixture")
}

fn fixture_public_service_bundle(version: &str, host: &str) -> SoraDeploymentBundleV1 {
    let container: SoraContainerManifestV1 =
        load_fixture_json("fixtures/soracloud/sora_container_manifest_v1.json");
    let mut service: SoraServiceManifestV1 =
        load_fixture_json("fixtures/soracloud/sora_service_manifest_v1.json");
    service.service_version = version.to_owned();
    if let Some(route) = service.route.as_mut() {
        route.host = host.to_owned();
    }
    service.container.manifest_hash = Hash::new(Encode::encode(&container));
    SoraDeploymentBundleV1 {
        schema_version: SORA_DEPLOYMENT_BUNDLE_VERSION_V1,
        container,
        service,
    }
}

fn world_with_service_deployment(
    bundle: SoraDeploymentBundleV1,
    config_generation: u64,
    service_configs: BTreeMap<String, SoraServiceConfigEntryV1>,
) -> World {
    let mut world = World::new();
    let service_name = bundle.service.service_name.clone();
    world.soracloud_service_revisions_mut_for_testing().insert(
        (
            bundle.service.service_name.to_string(),
            bundle.service.service_version.clone(),
        ),
        bundle.clone(),
    );
    world
        .soracloud_service_deployments_mut_for_testing()
        .insert(
            service_name.clone(),
            SoraServiceDeploymentStateV1 {
                schema_version:
                    iroha_data_model::soracloud::SORA_SERVICE_DEPLOYMENT_STATE_VERSION_V1,
                service_name,
                current_service_version: bundle.service.service_version.clone(),
                current_service_manifest_hash: bundle.service_manifest_hash(),
                current_container_manifest_hash: bundle.container_manifest_hash(),
                revision_count: 1,
                process_generation: 1,
                process_started_sequence: 1,
                active_rollout: None,
                last_rollout: None,
                config_generation,
                secret_generation: 0,
                service_configs,
                service_secrets: BTreeMap::new(),
                service_lease: None,
                lease_volume_states: Vec::new(),
            },
        );
    world
}

#[derive(Clone, Copy)]
enum ApiTestStreamTokenSignerMode {
    Sign,
    Unavailable,
    Refused,
    WrongSignature,
    QualificationDrift,
}

struct ApiTestStreamTokenSigner {
    signing_key: SigningKey,
    mode: ApiTestStreamTokenSignerMode,
    qualification_calls: std::sync::atomic::AtomicUsize,
}

impl ApiTestStreamTokenSigner {
    const HANDLE: &'static str = "pkcs11:prod/stream-token/api-tests";

    fn new(mode: ApiTestStreamTokenSignerMode) -> Self {
        Self {
            signing_key: SigningKey::from_bytes(&[0x51; 32]),
            mode,
            qualification_calls: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

impl StreamTokenRuntimeSigner for ApiTestStreamTokenSigner {
    fn handle(&self) -> &str {
        Self::HANDLE
    }

    fn public_key(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    fn qualification(
        &self,
    ) -> Result<StreamTokenRuntimeSignerQualificationV1, StreamTokenRuntimeSignerProbeErrorV1> {
        let call = self
            .qualification_calls
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(StreamTokenRuntimeSignerQualificationV1::new(
            if matches!(self.mode, ApiTestStreamTokenSignerMode::QualificationDrift) && call >= 3 {
                5
            } else {
                4
            },
            [0xb4; 32],
        ))
    }

    fn sign(
        &self,
        signing_payload: &[u8],
    ) -> Result<[u8; ed25519_dalek::SIGNATURE_LENGTH], StreamTokenSigningError> {
        match self.mode {
            ApiTestStreamTokenSignerMode::Sign => {
                Ok(self.signing_key.sign(signing_payload).to_bytes())
            }
            ApiTestStreamTokenSignerMode::Unavailable => Err(StreamTokenSigningError::Unavailable),
            ApiTestStreamTokenSignerMode::Refused => Err(StreamTokenSigningError::Refused),
            ApiTestStreamTokenSignerMode::WrongSignature => Ok(SigningKey::from_bytes(&[0x52; 32])
                .sign(signing_payload)
                .to_bytes()),
            ApiTestStreamTokenSignerMode::QualificationDrift => {
                Ok(self.signing_key.sign(signing_payload).to_bytes())
            }
        }
    }
}

fn stream_token_issuer_for_tests_with_mode(
    mode: ApiTestStreamTokenSignerMode,
) -> StreamTokenIssuer {
    let signer = Arc::new(ApiTestStreamTokenSigner::new(mode));
    let cfg = iroha_config::parameters::actual::SorafsTokenConfig {
        enabled: true,
        signer_handle: Some(ApiTestStreamTokenSigner::HANDLE.to_owned()),
        signer_public_key: Some(signer.public_key()),
        signer_revision: Some(4),
        signer_policy_digest: Some([0xb4; 32]),
        default_requests_per_minute: 3,
        ..iroha_config::parameters::actual::SorafsTokenConfig::default()
    };
    let runtime_signer: Arc<dyn StreamTokenRuntimeSigner> = signer;
    StreamTokenIssuer::from_config(
        &cfg,
        &[String::from(TEST_STREAM_TOKEN_API_TOKEN)],
        Some(runtime_signer),
    )
    .expect("valid config")
    .expect("issuer enabled")
}

fn stream_token_issuer_for_tests() -> StreamTokenIssuer {
    stream_token_issuer_for_tests_with_mode(ApiTestStreamTokenSignerMode::Sign)
}

const TEST_STREAM_TOKEN_API_TOKEN: &str = "stream-token-api-credential";

fn insert_stream_token_api_credential(headers: &mut HeaderMap) {
    headers.insert(
        crate::HEADER_API_TOKEN,
        HeaderValue::from_static(TEST_STREAM_TOKEN_API_TOKEN),
    );
}

fn storage_request_headers(client: &str, nonce: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::HeaderName::from_static(HEADER_SORA_CLIENT),
        header_value(client, "X-SoraFS-Client"),
    );
    headers.insert(
        header::HeaderName::from_static(HEADER_SORA_NONCE),
        header_value(nonce, "X-SoraFS-Nonce"),
    );
    headers
}

fn full_storage_fetch_request(manifest_id_hex: String, payload: &[u8]) -> StorageFetchRequestDto {
    StorageFetchRequestDto {
        manifest_id_hex,
        offset: 0,
        length: payload.len() as u64,
    }
}

fn car_range_headers_without_dag_scope(
    chunker_handle: &str,
    range_start: u64,
    range_end: u64,
    nonce: &str,
) -> HeaderMap {
    let mut headers = base_chunk_headers(chunker_handle, nonce);
    headers.insert(
        header::RANGE,
        HeaderValue::from_str(&format!("bytes={range_start}-{range_end}")).expect("range header"),
    );
    headers
}

fn base_car_range_headers(
    chunker_handle: &str,
    range_start: u64,
    range_end: u64,
    nonce: &str,
) -> HeaderMap {
    let mut headers =
        car_range_headers_without_dag_scope(chunker_handle, range_start, range_end, nonce);
    headers.insert(
        header::HeaderName::from_static(HEADER_DAG_SCOPE),
        HeaderValue::from_static("block"),
    );
    headers
}

fn insert_stream_token_header(headers: &mut HeaderMap, token_base64: &str) {
    headers.insert(
        header::HeaderName::from_static(HEADER_SORA_STREAM_TOKEN),
        header_value(token_base64, "X-SoraFS-Stream-Token"),
    );
}

fn insert_manifest_envelope_header(headers: &mut HeaderMap, envelope: &'static str) {
    headers.insert(
        header::HeaderName::from_static(HEADER_SORA_MANIFEST_ENVELOPE),
        HeaderValue::from_static(envelope),
    );
}

fn insert_alias_proof_headers(headers: &mut HeaderMap, alias: &str) {
    headers.insert(
        header::HeaderName::from_static(HEADER_SORA_NAME),
        header_value(alias, "Sora-Name"),
    );
    headers.insert(
        header::HeaderName::from_static(HEADER_SORA_PROOF),
        alias_proof_header(alias),
    );
}

fn car_range_headers(
    chunker_handle: &str,
    content_length: u64,
    token_base64: &str,
    nonce: &str,
) -> HeaderMap {
    let mut headers =
        base_car_range_headers(chunker_handle, 0, content_length.saturating_sub(1), nonce);
    insert_stream_token_header(&mut headers, token_base64);
    insert_manifest_envelope_header(&mut headers, "dummy-envelope");
    headers
}

fn base_chunk_headers(chunker_handle: &str, nonce: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::HeaderName::from_static(HEADER_SORA_CHUNKER),
        header_value(chunker_handle, "X-SoraFS-Chunker"),
    );
    headers.insert(
        header::HeaderName::from_static(HEADER_SORA_NONCE),
        header_value(nonce, "X-SoraFS-Nonce"),
    );
    headers
}

fn chunk_range_headers(
    chunker_handle: &str,
    chunk_digest_hex: &str,
    token_base64: &str,
    nonce: &str,
) -> HeaderMap {
    let mut headers = base_chunk_headers(chunker_handle, nonce);
    insert_stream_token_header(&mut headers, token_base64);
    insert_manifest_envelope_header(&mut headers, "dummy-envelope");
    headers.insert(
        header::HeaderName::from_static(HEADER_SORA_CHUNK_DIGEST),
        header_value(chunk_digest_hex, "X-SoraFS-Chunk-Digest"),
    );
    headers
}

fn provider_advert_cache(admission: AdmissionRegistry) -> ProviderAdvertCache {
    ProviderAdvertCache::new(
        vec![
            CapabilityType::ToriiGateway,
            CapabilityType::ChunkRangeFetch,
            CapabilityType::PotrMlDsa,
        ],
        Arc::new(admission),
    )
}

fn capability_token_context(fixture: &ProviderFixture, payload: Vec<u8>) -> TokenTestContext {
    let admission = fixture_admission_registry([&fixture.envelope]);
    let mut cache = provider_advert_cache(admission);
    cache
        .ingest(fixture.advert.clone(), fixture.advert.issued_at + 1)
        .expect("cache ingest");

    let (node, storage_dir) = sorafs_node_with_temp_storage();
    let manifest = manifest_for_payload(0x9B, &payload);
    let chunker_handle = format!(
        "{}.{}@{}",
        manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
    );
    seed_capacity_declaration(&node, fixture.provider_id(), &chunker_handle);
    let plan = CarBuildPlan::single_file(&payload).expect("plan");
    let mut reader = payload.as_slice();
    let manifest_id_hex = node
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest manifest");

    let mut app = unique_app_state(mk_app_state_for_tests());
    app.sorafs_cache = Some(Arc::new(RwLock::new(cache)));
    app.sorafs_node = node;
    let mut gateway_config = app.sorafs_gateway_config.clone();
    gateway_config.enforce_capabilities = true;
    gateway_config.enforce_admission = false;
    gateway_config.require_manifest_envelope = false;
    app.sorafs_gateway_config = gateway_config;
    rebuild_test_gateway_security(&mut app);
    let issuer = stream_token_issuer_for_tests();
    let verifying_key_hex = hex::encode(issuer.verifying_key_bytes());
    app.stream_token_issuer = Some(Arc::new(issuer));

    TokenTestContext {
        app: Arc::new(app),
        manifest_id_hex,
        provider_id_hex: hex::encode(fixture.provider_id()),
        verifying_key_hex,
        client_id: "capability-gateway".to_string(),
        _storage_dir: storage_dir,
    }
}

async fn assert_range_capability_enforcement<F, Fut>(
    context: &TokenTestContext,
    fixture: &ProviderFixture,
    base_port: u16,
    success_status: StatusCode,
    mut request: F,
) where
    F: FnMut(&'static str, u16) -> Fut,
    Fut: std::future::Future<Output = Response>,
{
    let provider_id = fixture.provider_id();
    let provider_id_hex = hex::encode(provider_id);
    assert_eq!(
        request("capability-allowed", base_port).await.status(),
        success_status
    );

    context
        .app
        .sorafs_chunk_range_overrides
        .insert(provider_id, false);
    let missing = request("capability-missing", base_port + 1).await;
    assert_capability_refusal(missing, "capability_missing", &provider_id_hex).await;

    context
        .app
        .sorafs_chunk_range_overrides
        .remove(&provider_id);
    if let Some(cache) = &context.app.sorafs_cache {
        cache
            .try_write()
            .expect("expire cached provider advert entry")
            .prune_stale(fixture.expires_at().saturating_add(TTL_SECS));
    }
    let unknown = request("capability-unknown", base_port + 2).await;
    assert_capability_refusal(unknown, "capability_state_unknown", &provider_id_hex).await;
}

fn canonical_fixture_car_stats(plan: &CarBuildPlan, payload: &[u8]) -> sorafs_car::CarWriteStats {
    sorafs_car::CarWriter::new(plan, payload)
        .expect("canonical fixture CAR writer")
        .write_to(std::io::sink())
        .expect("derive canonical fixture CAR archive stats")
}

fn manifest_builder_for_plan(plan: &CarBuildPlan, payload: &[u8]) -> ManifestBuilder {
    let car_stats = canonical_fixture_car_stats(plan, payload);
    ManifestBuilder::new()
        .root_cid(car_stats.root_cids[0].clone())
        .dag_codec(DagCodecId(car_stats.dag_codec))
        .chunking_from_profile(
            sorafs_chunker::ChunkProfile::DEFAULT,
            sorafs_manifest::BLAKE3_256_MULTIHASH_CODE,
        )
        .chunk_digest_sha3_256(compute_chunk_plan_digest_sha3(&plan.chunks))
        .por_root(
            sorafs_car::compute_por_root(payload, &plan)
                .expect("derive canonical fixture PoR root"),
        )
        .content_length(plan.content_length)
        .car_digest(car_stats.car_archive_digest.into())
        .car_size(car_stats.car_size)
        .pin_policy(PinPolicy::default())
        .governance(test_governance_proofs())
}

fn two_file_site_plan(index_bytes: &[u8], asset_bytes: &[u8]) -> (CarBuildPlan, Vec<u8>) {
    CarBuildPlan::from_files_with_profile(
        vec![
            FileEntry {
                path: vec!["assets".to_owned(), "app.js".to_owned()],
                data: asset_bytes.to_vec(),
            },
            FileEntry {
                path: vec!["index.html".to_owned()],
                data: index_bytes.to_vec(),
            },
        ],
        sorafs_chunker::ChunkProfile::DEFAULT,
    )
    .expect("directory plan")
}

fn single_file_site_plan(index_bytes: &[u8]) -> (CarBuildPlan, Vec<u8>) {
    CarBuildPlan::from_files_with_profile(
        vec![FileEntry {
            path: vec!["index.html".to_owned()],
            data: index_bytes.to_vec(),
        }],
        sorafs_chunker::ChunkProfile::DEFAULT,
    )
    .expect("single-file site plan")
}

fn dual_site_fixture(
    old_seed: u8,
    old_index: &[u8],
    new_seed: u8,
    new_index: &[u8],
) -> (sorafs_node::NodeHandle, TempDir, ManifestV1, ManifestV1) {
    let (node, temp_dir) = sorafs_node_with_temp_storage();
    let (old_plan, old_payload) = single_file_site_plan(old_index);
    let (new_plan, new_payload) = single_file_site_plan(new_index);
    let old_manifest = manifest_for_payload(old_seed, &old_payload);
    let new_manifest = manifest_for_payload(new_seed, &new_payload);
    let mut old_reader = old_payload.as_slice();
    node.ingest_manifest(&old_manifest, &old_plan, &mut old_reader)
        .expect("ingest old site payload");
    let mut new_reader = new_payload.as_slice();
    node.ingest_manifest(&new_manifest, &new_plan, &mut new_reader)
        .expect("ingest new site payload");
    (node, temp_dir, old_manifest, new_manifest)
}

fn ingested_site_fixture(
    seed: u8,
    plan: &CarBuildPlan,
    payload: &[u8],
) -> (AppState, TempDir, ManifestV1, String) {
    let app = mk_app_state_for_tests();
    let mut inner = unique_app_state(app);
    let (node, temp_dir) = sorafs_node_with_temp_storage();
    let manifest = manifest_for_payload(seed, payload);
    let content_cid = encode_content_cid(&manifest.root_cid);
    let mut reader = payload;
    node.ingest_manifest(&manifest, plan, &mut reader)
        .expect("ingest site payload");
    inner.sorafs_node = node;
    (inner, temp_dir, manifest, content_cid)
}

fn enable_taira_cid_hosting(app: &mut AppState) {
    let hosting = &mut app.sorafs_gateway_config.untrusted_hosting;
    hosting.enabled = true;
    hosting.cid_host_suffixes.taira = "sorafs.taira.sora.org".to_owned();
}

fn enable_taira_path_gateway_redirect(app: &mut AppState) {
    enable_taira_cid_hosting(app);
    let hosting = &mut app.sorafs_gateway_config.untrusted_hosting;
    hosting.path_gateway_redirect = true;
    hosting.redirect_html_only = true;
}

fn site_host_headers(host: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(header::HOST, header_value(host, "site host"));
    headers
}

fn taira_site_binding(manifest: &ManifestV1) -> Arc<crate::sorafs::site::SiteBindingsDocument> {
    Arc::new(crate::sorafs::site::SiteBindingsDocument {
        version: 1,
        sites: vec![crate::sorafs::site::SiteBinding {
            hostname: "taira.sora.org".to_owned(),
            manifest_digest_hex: hex::encode(
                manifest.digest().expect("site manifest digest").as_bytes(),
            ),
            index_document: None,
            spa_fallback: Some(true),
        }],
    })
}

async fn site_root_body(state: SharedAppState, host: &str, context: &'static str) -> Bytes {
    let response = handle_get_sorafs_site_root(State(state), site_host_headers(host)).await;
    assert_eq!(response.status(), StatusCode::OK);
    collect_body_bytes(response.into_body(), context).await
}

async fn site_manifest_json(state: SharedAppState, host: &str, context: &'static str) -> Value {
    let response = handle_get_sorafs_site_manifest(
        State(state),
        site_host_headers(host),
        axum::extract::RawQuery(None),
    )
    .await;
    ok_json(response, context).await
}

fn manifest_for_payload(seed: u8, payload: &[u8]) -> ManifestV1 {
    let plan = CarBuildPlan::single_file(payload).expect("canonical fixture chunk plan");
    manifest_builder_for_plan(&plan, payload)
        .push_alias(AliasClaim {
            name: "test".into(),
            namespace: "alias".into(),
            proof: vec![0xAA; 16],
        })
        .add_metadata("test.fixture_seed", format!("{seed:02x}"))
        .build()
        .expect("manifest")
}

#[test]
fn canonical_manifest_fixture_separates_digest_domains() {
    let payload = b"raw payload, CARv1 section, and CAR archive domains";
    let plan = CarBuildPlan::single_file(payload).expect("canonical fixture chunk plan");
    let car_stats = canonical_fixture_car_stats(&plan, payload);

    assert_ne!(plan.payload_digest, car_stats.car_payload_digest);
    assert_ne!(plan.payload_digest, car_stats.car_archive_digest);
    assert_ne!(car_stats.car_payload_digest, car_stats.car_archive_digest);

    let manifest = manifest_for_payload(0xA5, payload);
    assert_eq!(
        manifest.car_digest,
        *car_stats.car_archive_digest.as_bytes()
    );
    assert_eq!(manifest.car_size, car_stats.car_size);
}

fn seed_capacity_declaration(
    node: &sorafs_node::NodeHandle,
    provider_id: [u8; 32],
    chunker_handle: &str,
) {
    let declaration = CapacityDeclarationV1 {
        version: CAPACITY_DECLARATION_VERSION_V1,
        provider_id,
        stake: StakePointer {
            pool_id: [0x5A; 32],
            stake_amount: "1".parse().expect("canonical XOR stake"),
        },
        committed_capacity_gib: 1,
        chunker_commitments: vec![ChunkerCommitmentV1 {
            profile_id: chunker_handle.to_string(),
            profile_aliases: None,
            committed_gib: 1,
            capability_refs: vec![
                CapabilityType::ToriiGateway,
                CapabilityType::ChunkRangeFetch,
            ],
        }],
        lane_commitments: Vec::new(),
        pricing: None,
        valid_from: 0,
        valid_until: 10,
        metadata: Vec::new(),
    };
    let declaration_bytes = to_bytes(&declaration).expect("encode capacity declaration fixture");
    let record = CapacityDeclarationRecord::new(
        ProviderId::new(provider_id),
        declaration_bytes,
        declaration.committed_capacity_gib,
        0,
        0,
        10,
        Metadata::default(),
    );
    node.reconcile_finalized_capacity(
        sorafs_node::capacity::CapacityFinalizedCursorV1 {
            height: 1,
            block_hash: [0xC1; 32],
        },
        sorafs_node::capacity::CapacityReconcileModeV1::FullRebuild,
        record.provider_id,
        Some(&record),
        &[],
    )
    .expect("reconcile capacity declaration");
}

struct TokenTestContext {
    app: SharedAppState,
    manifest_id_hex: String,
    provider_id_hex: String,
    verifying_key_hex: String,
    client_id: String,
    _storage_dir: TempDir,
}

impl TokenTestContext {
    fn manifest(&self) -> StoredManifest {
        self.app
            .sorafs_node
            .manifest_metadata(&self.manifest_id_hex)
            .expect("token test manifest")
    }

    fn request(&self, overrides: TokenOverrides) -> StreamTokenRequestDto {
        self.request_for_provider(self.provider_id_hex.clone(), overrides)
    }

    fn request_for_provider(
        &self,
        provider_id_hex: String,
        overrides: TokenOverrides,
    ) -> StreamTokenRequestDto {
        StreamTokenRequestDto {
            manifest_id_hex: self.manifest_id_hex.clone(),
            provider_id_hex,
            ttl_secs: overrides.ttl_secs,
            max_streams: overrides.max_streams,
            rate_limit_bytes: overrides.rate_limit_bytes,
            requests_per_minute: overrides.requests_per_minute,
        }
    }

    fn headers(&self, client: &str, nonce: &str) -> HeaderMap {
        let mut headers = self.unauthenticated_headers(client, nonce);
        insert_stream_token_api_credential(&mut headers);
        headers
    }

    fn unauthenticated_headers(&self, client: &str, nonce: &str) -> HeaderMap {
        storage_request_headers(client, nonce)
    }

    async fn issue(&self, headers: HeaderMap, request: StreamTokenRequestDto) -> Response {
        handle_post_sorafs_storage_token(State(self.app.clone()), headers, JsonOnly(request)).await
    }

    async fn issue_default(&self, headers: HeaderMap) -> Response {
        self.issue(headers, self.request(TokenOverrides::default()))
            .await
    }

    async fn car_range(&self, headers: HeaderMap, port: u16) -> Response {
        self.car_range_from(
            headers,
            ConnectInfo(SocketAddr::from(([127, 0, 0, 1], port))),
        )
        .await
    }

    async fn car_range_from(
        &self,
        headers: HeaderMap,
        remote: ConnectInfo<SocketAddr>,
    ) -> Response {
        handle_get_sorafs_storage_car_range(
            State(self.app.clone()),
            Path(self.manifest_id_hex.clone()),
            headers,
            remote,
        )
        .await
    }

    async fn chunk_range(
        &self,
        chunk_digest_hex: String,
        headers: HeaderMap,
        port: u16,
    ) -> Response {
        handle_get_sorafs_storage_chunk(
            State(self.app.clone()),
            Path((self.manifest_id_hex.clone(), chunk_digest_hex)),
            headers,
            ConnectInfo(SocketAddr::from(([127, 0, 0, 1], port))),
        )
        .await
    }

    async fn full_car_headers(
        &self,
        nonce: &str,
        overrides: TokenOverrides,
    ) -> (StoredManifest, HeaderMap) {
        let manifest = self.manifest();
        let token = issue_token_base64(self, overrides).await;
        let mut headers = base_car_range_headers(
            manifest.chunk_profile_handle(),
            0,
            manifest.content_length().saturating_sub(1),
            nonce,
        );
        insert_stream_token_header(&mut headers, &token);
        (manifest, headers)
    }

    async fn full_car_alias_headers(
        &self,
        nonce: &str,
        overrides: TokenOverrides,
    ) -> (StoredManifest, HeaderMap) {
        let (manifest, mut headers) = self.full_car_headers(nonce, overrides).await;
        insert_alias_proof_headers(&mut headers, "alias/test");
        (manifest, headers)
    }
}

fn token_test_context() -> TokenTestContext {
    token_test_context_with_payload(b"stream token payload fixture".to_vec())
}

#[cfg(feature = "telemetry")]
fn isolated_test_telemetry() -> crate::routing::MaybeTelemetry {
    let metrics = Arc::new(iroha_telemetry::metrics::Metrics::default());
    let telemetry = iroha_core::telemetry::Telemetry::new(metrics, true);
    crate::routing::MaybeTelemetry::from_profile(
        Some(telemetry),
        iroha_config::parameters::actual::TelemetryProfile::Full,
    )
}

fn token_test_context_with_payload(payload: Vec<u8>) -> TokenTestContext {
    token_test_context_with_payload_and_signer_mode(payload, ApiTestStreamTokenSignerMode::Sign)
}

fn token_test_context_with_payload_and_signer_mode(
    payload: Vec<u8>,
    signer_mode: ApiTestStreamTokenSignerMode,
) -> TokenTestContext {
    let mut app = unique_app_state(mk_app_state_for_tests());
    #[cfg(feature = "telemetry")]
    {
        app.telemetry = isolated_test_telemetry();
    }
    let (node, storage_dir) = sorafs_node_with_temp_storage();

    let manifest = manifest_for_payload(0x42, &payload);
    let plan = CarBuildPlan::single_file(&payload).expect("plan");
    let mut reader = payload.as_slice();
    let manifest_id_hex = node
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest manifest");

    app.sorafs_node = node;
    let provider_id = [0xAB; 32];
    let provider_id_hex = hex::encode(provider_id);

    // Tests exercise manifest envelope gating explicitly; disable by default here
    // so individual cases can opt in to stricter enforcement.
    app.sorafs_gateway_config.require_manifest_envelope = false;
    let signer = Arc::new(ApiTestStreamTokenSigner::new(signer_mode));
    let token_config = SorafsTokenConfig {
        enabled: true,
        signer_handle: Some(ApiTestStreamTokenSigner::HANDLE.to_owned()),
        signer_public_key: Some(signer.public_key()),
        signer_revision: Some(4),
        signer_policy_digest: Some([0xb4; 32]),
        key_version: 7,
        default_requests_per_minute: 3,
        ..SorafsTokenConfig::default()
    };

    let runtime_signer: Arc<dyn StreamTokenRuntimeSigner> = signer;
    let issuer = StreamTokenIssuer::from_config(
        &token_config,
        &[String::from(TEST_STREAM_TOKEN_API_TOKEN)],
        Some(runtime_signer),
    )
    .expect("token config valid")
    .expect("stream token issuer enabled");
    let issuer = Arc::new(issuer);
    let verifying_key_hex = hex::encode(issuer.verifying_key_bytes());
    app.stream_token_issuer = Some(issuer);
    app.api_tokens_set = Arc::new(std::collections::HashSet::from([String::from(
        TEST_STREAM_TOKEN_API_TOKEN,
    )]));

    let chunker_handle = format!(
        "{}.{}@{}",
        manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
    );
    seed_capacity_declaration(&app.sorafs_node, provider_id, &chunker_handle);

    app.sorafs_gateway_config.enforce_admission = false;
    rebuild_test_gateway_security(&mut app);
    let client_id = "gateway-beta".to_string();
    let app = Arc::new(app);

    TokenTestContext {
        app,
        manifest_id_hex,
        provider_id_hex,
        verifying_key_hex,
        client_id,
        _storage_dir: storage_dir,
    }
}

async fn issue_token_base64(context: &TokenTestContext, overrides: TokenOverrides) -> String {
    let response = context
        .issue(
            context.headers(&context.client_id, "issuer-nonce"),
            context.request(overrides),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let (_, body) = response.into_parts();
    let body_bytes = collect_body_bytes(body, "collect token body").await;
    let value: Value = norito::json::from_slice(&body_bytes).expect("decode token response");
    value
        .get("token_base64")
        .json_str()
        .expect("token base64 present")
        .to_string()
}

fn signed_test_token(body: StreamTokenBodyV1) -> String {
    let signing_key = ed25519_dalek::SigningKey::from_bytes(&[0x51; 32]);
    let token = StreamTokenV1::sign(body, &signing_key).expect("sign stream token fixture");
    encode_token_base64(&token).expect("encode stream token fixture")
}

fn enforcement_headers(token_base64: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        header::HeaderName::from_static(HEADER_SORA_STREAM_TOKEN),
        header_value(token_base64, "X-SoraFS-Stream-Token"),
    );
    headers
}

fn enforcement_route(requested_bytes: u64) -> StreamTokenRequestRouteV1 {
    StreamTokenRequestRouteV1::car_range(0, requested_bytes - 1)
        .expect("test range must be canonical")
}

fn sample_por_artifacts() -> (PorChallengeV1, PorProofV1, AuditVerdictV1) {
    let descriptor = sorafs_manifest::chunker_registry::default_descriptor();
    let chunker_handle = format!(
        "{}.{}@{}",
        descriptor.namespace, descriptor.name, descriptor.semver
    );
    let manifest_digest = [0xBB; 32];
    let provider_id = [0xCC; 32];
    let epoch_id = 444;
    let drand_round = 555;
    let drand_randomness = [0xED; 32];
    let vrf_output = [0xEE; 32];
    let seed = derive_challenge_seed(
        &drand_randomness,
        Some(&vrf_output),
        &manifest_digest,
        epoch_id,
    );
    let challenge_id =
        derive_challenge_id(&seed, &manifest_digest, &provider_id, epoch_id, drand_round);

    let challenge = PorChallengeV1 {
        version: POR_CHALLENGE_VERSION_V1,
        challenge_id,
        manifest_digest,
        provider_id,
        epoch_id,
        drand_round,
        drand_randomness,
        drand_signature: [0xF1; 48],
        vrf_output: Some(vrf_output),
        vrf_proof: Some(iroha_crypto::vrf::VrfProof::SigInG1([0xF2; 48])),
        forced: false,
        chunking_profile: chunker_handle,
        seed,
        sample_tier: 1,
        sample_count: 1,
        sample_indices: vec![0],
        issued_at: 1_700_000_000,
        deadline_at: 1_700_000_600,
    };

    let proof = PorProofV1 {
        version: POR_PROOF_VERSION_V1,
        challenge_id: challenge.challenge_id,
        manifest_digest: challenge.manifest_digest,
        provider_id: challenge.provider_id,
        samples: vec![PorProofSampleV1 {
            sample_index: 0,
            chunk_offset: 0,
            chunk_size: 65_536,
            chunk_digest: [0x11; 32],
            leaf_digest: [0x22; 32],
        }],
        auth_path: vec![[0x33; 32]],
        signature: AdvertSignature {
            algorithm: SignatureAlgorithm::Ed25519,
            public_key: vec![0x44; 32],
            signature: vec![0x55; 64],
        },
        submitted_at: 1_700_000_100,
    };

    let verdict = AuditVerdictV1 {
        version: AUDIT_VERDICT_VERSION_V1,
        manifest_digest: challenge.manifest_digest,
        provider_id: challenge.provider_id,
        challenge_id: challenge.challenge_id,
        proof_digest: Some(proof.proof_digest()),
        outcome: AuditOutcomeV1::Success,
        failure_reason: None,
        decided_at: 1_700_000_200,
        auditor_signatures: vec![AdvertSignature {
            algorithm: SignatureAlgorithm::Ed25519,
            public_key: vec![0x66; 32],
            signature: vec![0x77; 64],
        }],
        metadata: Vec::new(),
    };

    (challenge, proof, verdict)
}

include!("../../admission_format_tests.rs");

fn capacity_snapshot_records() -> (
    RegistryDeclaration,
    RegistryFeeLedgerEntry,
    RegistryCreditLedgerEntry,
    RegistryDispute,
) {
    (
        RegistryDeclaration {
            provider_id_hex: "aa".into(),
            committed_capacity_gib: 10,
            registered_epoch: 1,
            valid_from_epoch: 2,
            valid_until_epoch: 3,
            declaration_json: json_object(vec![json_entry("version", 1u64)]),
            metadata_json: Value::Object(Map::new()),
        },
        RegistryFeeLedgerEntry {
            provider_id_hex: "aa".into(),
            total_declared_gib: 100,
            total_utilised_gib: 80,
            storage_fee: 30_u64.into(),
            egress_fee: 12_u64.into(),
            accrued_fee: 42_u64.into(),
            expected_settlement: 84_u64.into(),
            penalty_slashed: Quantity::zero(),
            penalty_events: 0,
            last_updated_epoch: 4,
        },
        RegistryCreditLedgerEntry {
            provider_id_hex: "aa".into(),
            available_credit: 1_000_u64.into(),
            bonded: 500_u64.into(),
            required_bond: 400_u64.into(),
            expected_settlement: 300_u64.into(),
            onboarding_epoch: 1,
            last_settlement_epoch: 2,
            low_balance_since_epoch: None,
            slashed: Quantity::zero(),
            under_delivery_strikes: 0,
            last_penalty_epoch: None,
            metadata_json: Value::Object(Map::new()),
        },
        RegistryDispute {
            dispute_id_hex: "01".repeat(32),
            provider_id_hex: "aa".into(),
            complainant_id_hex: "bb".repeat(32),
            replication_order_id_hex: Some("cc".repeat(32)),
            kind: "replication_shortfall".into(),
            submitted_epoch: 9,
            description: "provider missed ingestion window".into(),
            requested_remedy: Some("slash stake".into()),
            status: "pending".into(),
            resolution_epoch: None,
            resolution_outcome: None,
            resolution_notes: None,
            evidence_digest_hex: "dd".repeat(32),
            evidence_media_type: Some("application/zip".into()),
            evidence_uri: Some("https://example.com/evidence.zip".into()),
            evidence_size_bytes: Some(1024),
            dispute_b64: "ZGlzcHV0ZQ==".into(),
        },
    )
}

#[test]
fn snapshot_to_json_renders_counts() {
    let (declaration, ledger, credit, _) = capacity_snapshot_records();
    let snapshot = CapacitySnapshot {
        declaration_count: 1,
        fee_ledger_count: 1,
        credit_ledger_count: 1,
        dispute_count: 0,
        declarations: vec![declaration],
        fee_ledger: vec![ledger],
        credit_ledger: vec![credit],
        disputes: Vec::new(),
    };
    let json = snapshot_to_json(snapshot, DEFAULT_LIST_LIMIT).expect("serialize snapshot");
    let map = json.as_object().expect("json object");
    assert_eq!(map.get("declaration_count").json_u64(), Some(1));
    assert_eq!(map.get("ledger_count").json_u64(), Some(1));
    assert_eq!(map.get("credit_ledger_count").json_u64(), Some(1));
    assert_eq!(map.get("dispute_count").json_u64(), Some(0));
    assert_eq!(map.get("returned_declaration_count").json_u64(), Some(1));
    assert_eq!(map.get("returned_ledger_count").json_u64(), Some(1));
    assert_eq!(map.get("returned_credit_ledger_count").json_u64(), Some(1));
    assert_eq!(map.get("returned_dispute_count").json_u64(), Some(0));
    assert_eq!(map.get("limit").json_u64(), Some(DEFAULT_LIST_LIMIT as u64));
    assert_eq!(map.get("truncated_declarations").json_bool(), Some(false));
    assert_eq!(map.get("truncated_fee_ledger").json_bool(), Some(false));
    assert_eq!(map.get("truncated_credit_ledger").json_bool(), Some(false));
    assert_eq!(map.get("truncated_disputes").json_bool(), Some(false));
    assert!(!map.contains_key("local_usage"));
    assert!(map.get("disputes").is_some());
    assert!(map.get("credit_ledger").is_some());
}

#[test]
fn capacity_state_limit_bounds_snapshot_arrays() {
    let (declaration, ledger, credit, dispute) = capacity_snapshot_records();
    let snapshot = CapacitySnapshot {
        declaration_count: 2,
        fee_ledger_count: 2,
        credit_ledger_count: 2,
        dispute_count: 2,
        declarations: vec![
            declaration.clone(),
            RegistryDeclaration {
                provider_id_hex: "ab".into(),
                ..declaration
            },
        ],
        fee_ledger: vec![
            ledger.clone(),
            RegistryFeeLedgerEntry {
                provider_id_hex: "ab".into(),
                ..ledger
            },
        ],
        credit_ledger: vec![
            credit.clone(),
            RegistryCreditLedgerEntry {
                provider_id_hex: "ab".into(),
                ..credit
            },
        ],
        disputes: vec![
            dispute.clone(),
            RegistryDispute {
                dispute_id_hex: "02".repeat(32),
                ..dispute
            },
        ],
    };
    let json = snapshot_to_json(snapshot, 1).expect("serialize limited snapshot");
    let map = json.as_object().expect("json object");
    assert_eq!(map.get("declaration_count").json_u64(), Some(2));
    assert_eq!(map.get("ledger_count").json_u64(), Some(2));
    assert_eq!(map.get("credit_ledger_count").json_u64(), Some(2));
    assert_eq!(map.get("dispute_count").json_u64(), Some(2));
    assert_eq!(map.get("returned_declaration_count").json_u64(), Some(1));
    assert_eq!(map.get("returned_ledger_count").json_u64(), Some(1));
    assert_eq!(map.get("returned_credit_ledger_count").json_u64(), Some(1));
    assert_eq!(map.get("returned_dispute_count").json_u64(), Some(1));
    assert_eq!(map.get("limit").json_u64(), Some(1));
    assert_eq!(map.get("truncated_declarations").json_bool(), Some(true));
    assert_eq!(map.get("truncated_fee_ledger").json_bool(), Some(true));
    assert_eq!(map.get("truncated_credit_ledger").json_bool(), Some(true));
    assert_eq!(map.get("truncated_disputes").json_bool(), Some(true));
    assert_eq!(map.get("declarations").json_array().map(Vec::len), Some(1));
    assert_eq!(map.get("fee_ledger").json_array().map(Vec::len), Some(1));
    assert_eq!(map.get("credit_ledger").json_array().map(Vec::len), Some(1));
    assert_eq!(map.get("disputes").json_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn provider_list_limit_bounds_cached_adverts() {
    let fixture_a = make_signed_advert_with_host_and_provider("a.storage.example.test", [0x11; 32]);
    let fixture_b = make_signed_advert_with_host_and_provider("b.storage.example.test", [0x22; 32]);
    let app = app_state_with_seeded_cache_for_fixtures(&[fixture_a, fixture_b]);

    let response = handle_get_sorafs_providers(
        State(app),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let value = ok_json(response, "collect provider list body").await;
    assert_eq!(value.get("count").json_u64(), Some(2));
    assert_eq!(value.get("returned_count").json_u64(), Some(1));
    assert_eq!(value.get("limit").json_u64(), Some(1));
    assert_eq!(value.get("truncated").json_bool(), Some(true));
    assert_eq!(value.get("providers").json_array().map(Vec::len), Some(1));
}

#[tokio::test]
async fn post_provider_advert_accepts_valid_payload() {
    let fixture = make_signed_advert();
    let app = app_state_with_cache(&fixture);

    let bytes = Bytes::from(norito::to_bytes(fixture.advert()).expect("encode advert"));
    let response = handle_post_sorafs_provider_advert(State(app.clone()), bytes).await;
    let status = response.status();
    let body_bytes = collect_body_bytes(response.into_body(), "collect body").await;
    assert_eq!(
        status,
        StatusCode::OK,
        "unexpected status {status} with body: {}",
        String::from_utf8_lossy(&body_bytes)
    );
    let value: Value = norito::json::from_slice(&body_bytes).expect("decode JSON");
    assert_eq!(value.get("status").json_str(), Some("stored"));

    let cache = app
        .sorafs_cache
        .as_ref()
        .expect("cache enabled")
        .read()
        .await;
    assert_eq!(cache.len(), 1);
    let record = cache
        .record_by_provider(&fixture.advert().body.provider_id)
        .expect("record stored");
    assert!(record.warnings().is_empty());
}

#[tokio::test]
async fn post_provider_advert_rejects_invalid_payload() {
    let fixture = make_signed_advert();
    let app = app_state_with_cache(&fixture);

    let response = handle_post_sorafs_provider_advert(
        State(app.clone()),
        Bytes::from_static(b"not a valid advert payload"),
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let cache = app
        .sorafs_cache
        .as_ref()
        .expect("cache enabled")
        .read()
        .await;
    assert!(cache.is_empty());
}

#[tokio::test]
async fn disabled_provider_advert_and_capacity_routes_return_not_found() {
    let app = mk_app_state_for_tests();
    let response =
        handle_post_sorafs_provider_advert(State(app.clone()), Bytes::from_static(b"anything"))
            .await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND, "provider advert");
    let response =
        handle_get_sorafs_capacity_state(State(app), axum::extract::RawQuery(None)).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND, "capacity state");
}

#[tokio::test]
async fn pin_registry_respects_norito_accept_header() {
    let app = mk_app_state_for_tests();
    let mut inner = unique_app_state(app);
    let (node, _dir) = sorafs_node_with_temp_storage();
    inner.sorafs_node = node;
    let app = Arc::new(inner);

    let response = handle_get_sorafs_pin_registry(
        State(app),
        axum::extract::RawQuery(None),
        Some(ExtractAccept(axum::http::HeaderValue::from_static(
            crate::utils::NORITO_MIME_TYPE,
        ))),
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    let content_type = header_text(response.headers(), axum::http::header::CONTENT_TYPE)
        .expect("content-type header");
    assert_eq!(content_type, crate::utils::NORITO_MIME_TYPE);

    let body_bytes = collect_body_bytes(response.into_body(), "collect body").await;
    assert!(
        !body_bytes.is_empty(),
        "Norito response body should not be empty"
    );
}

#[tokio::test]
async fn pin_manifest_readback_is_finalized_native_state_without_local_storage() {
    let app = mk_app_state_for_tests();
    let mut block = app.state.block(default_block_header());
    let mut tx = block.transaction();
    let manifest_digest = ManifestDigest::new([0x61; 32]);
    let manifest_root_cid = canonical_fixture_manifest_root_cid();
    let issuer = test_account();
    let policy = RegistryPinPolicy::default();
    let content_length = 4096;
    let mut manifest_record = PinManifestRecord::new(
        manifest_digest.clone(),
        manifest_root_cid,
        default_chunker_handle(),
        [0xA1; 32],
        [0xA2; 32],
        content_length,
        policy,
        issuer.clone(),
        5,
        None,
        None,
        Metadata::default(),
    );
    manifest_record.approve(7, None);
    tx.world_mut_for_testing()
        .pin_manifests_mut_for_testing()
        .insert(manifest_digest.clone(), manifest_record);
    tx.apply();
    block.commit().expect("commit pin manifest readback seed");

    let response = handle_get_sorafs_pin_manifest(
        State(app.clone()),
        Path(hex::encode(manifest_digest.as_bytes())),
        axum::extract::RawQuery(None),
        None,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_header_name(response.headers(), CACHE_CONTROL, "no-store, max-age=0");
    let body_bytes = collect_body_bytes(response.into_body(), "collect body").await;
    let finalized: iroha_data_model::sorafs::pin_registry::PinManifestFinalizedRecordV1 =
        norito::json::from_slice(&body_bytes).expect("decode finalized native record");
    assert_eq!(finalized.manifest.digest, manifest_digest);
    assert_eq!(finalized.manifest.por_root, [0xA2; 32]);
    assert_eq!(finalized.manifest.content_length, content_length);
    assert!(matches!(finalized.manifest.status, PinStatus::Approved(7)));
    assert_ne!(finalized.finalized_cursor.height, 0);
    assert_ne!(finalized.finalized_cursor.block_hash, [0; 32]);

    let anchored_query = format!(
        "expected_finalized_height={}&expected_finalized_block_hash_hex={}",
        finalized.finalized_cursor.height,
        hex::encode(finalized.finalized_cursor.block_hash)
    );
    let anchored = handle_get_sorafs_pin_manifest(
        State(app.clone()),
        Path(hex::encode(manifest_digest.as_bytes())),
        axum::extract::RawQuery(Some(anchored_query)),
        None,
    )
    .await;
    assert_eq!(anchored.status(), StatusCode::OK);

    let mut stale_block_hash = finalized.finalized_cursor.block_hash;
    stale_block_hash[0] ^= 0xFF;
    let stale = handle_get_sorafs_pin_manifest(
        State(app),
        Path(hex::encode(manifest_digest.as_bytes())),
        axum::extract::RawQuery(Some(format!(
            "expected_finalized_height={}&expected_finalized_block_hash_hex={}",
            finalized.finalized_cursor.height,
            hex::encode(stale_block_hash)
        ))),
        None,
    )
    .await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn capacity_state_returns_empty_snapshot() {
    let app = mk_app_state_for_tests();
    let mut inner = unique_app_state(app);
    let (node, _dir) = sorafs_node_with_temp_storage();
    inner.sorafs_node = node;
    let app = Arc::new(inner);

    let response = handle_get_sorafs_capacity_state(
        State(app),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let value = ok_json(response, "collect body").await;
    assert_eq!(value.get("declaration_count").json_u64(), Some(0));
    assert_eq!(value.get("ledger_count").json_u64(), Some(0));
    assert_eq!(value.get("limit").json_u64(), Some(1));
    assert_eq!(value.get("returned_declaration_count").json_u64(), Some(0));
    assert!(
        !value
            .as_object()
            .expect("capacity response object")
            .contains_key("local_usage")
    );
}

#[tokio::test]
async fn storage_manifest_endpoint_returns_manifest_payload() {
    let app = mk_app_state_for_tests();
    let mut inner = unique_app_state(app);
    let (node, _dir) = sorafs_node_with_temp_storage();

    let (plan, payload) = CarBuildPlan::from_files_with_profile(
        vec![
            FileEntry {
                path: vec!["assets".to_owned(), "first.bin".to_owned()],
                data: b"first manifest export payload".to_vec(),
            },
            FileEntry {
                path: vec!["assets".to_owned(), "second.bin".to_owned()],
                data: b"second manifest export payload".to_vec(),
            },
            FileEntry {
                path: vec!["index.html".to_owned()],
                data: b"manifest export index".to_vec(),
            },
        ],
        sorafs_chunker::ChunkProfile::DEFAULT,
    )
    .expect("directory plan");
    let manifest = manifest_builder_for_plan(&plan, &payload)
        .build()
        .expect("manifest");

    let manifest_bytes = norito::to_bytes(&manifest).expect("encode manifest");
    let mut reader = payload.as_slice();
    let manifest_id = node
        .ingest_manifest(&manifest, &plan, &mut reader)
        .expect("ingest manifest");

    inner.sorafs_node = node;
    let chunker_handle = format!(
        "{}.{}@{}",
        manifest.chunking.namespace, manifest.chunking.name, manifest.chunking.semver
    );
    seed_capacity_declaration(&inner.sorafs_node, [0xAA; 32], &chunker_handle);
    let state = Arc::new(inner);

    let response = handle_get_sorafs_storage_manifest(
        State(state.clone()),
        Path(manifest_id.clone()),
        axum::extract::RawQuery(None),
    )
    .await;
    let value = ok_json(response, "storage manifest").await;

    assert_eq!(
        value.get("manifest_id_hex").json_str().map(str::to_owned),
        Some(manifest_id.clone())
    );
    assert_value_u64(&value, "content_length", plan.content_length);
    assert_file_page(&value, 3, 3, 3, false);
    assert_eq!(value.get("offset").json_u64(), Some(0));
    let manifest_b64 = value
        .get("manifest_b64")
        .json_str()
        .expect("manifest_b64 present");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(manifest_b64.as_bytes())
        .expect("decode manifest");
    assert_eq!(decoded, manifest_bytes);

    let paged_response = handle_get_sorafs_storage_manifest(
        State(state.clone()),
        Path(manifest_id.clone()),
        axum::extract::RawQuery(Some("offset=1&limit=1".to_owned())),
    )
    .await;
    let paged = ok_json(paged_response, "paged storage manifest").await;
    assert_file_page(&paged, 3, 1, 1, true);
    assert_eq!(paged.get("offset").json_u64(), Some(1));
    let paged_files = paged.get("files").json_array().expect("paged files");
    assert_eq!(paged_files.len(), 1);
    assert_eq!(
        paged_files[0]
            .get("path")
            .json_array()
            .and_then(|path| path.last())
            .json_str(),
        Some("second.bin")
    );

    let remaining_response = handle_get_sorafs_storage_manifest(
        State(state),
        Path(manifest_id),
        axum::extract::RawQuery(Some("offset=1".to_owned())),
    )
    .await;
    let remaining = ok_json(remaining_response, "remaining storage manifest").await;
    assert_file_page(&remaining, 3, 2, 2, false);
    assert_eq!(remaining.get("offset").json_u64(), Some(1));
}

#[tokio::test]
async fn site_binding_serves_manifest_and_spa_fallback() {
    let index_bytes = b"<!doctype html><title>Taira</title>";
    let asset_bytes = b"console.log('taira');";
    let (plan, payload) = two_file_site_plan(index_bytes, asset_bytes);
    let (mut inner, _dir, manifest, content_cid) = ingested_site_fixture(0xD4, &plan, &payload);
    inner.sorafs_site_bindings = Some(taira_site_binding(&manifest));
    enable_taira_cid_hosting(&mut inner);
    let state = Arc::new(inner);

    let root_response =
        handle_get_sorafs_site_root(State(state.clone()), site_host_headers("taira.sora.org"))
            .await;
    assert_eq!(root_response.status(), StatusCode::OK);
    assert_eq!(
        root_response.headers().get(header::CONTENT_TYPE),
        Some(&HeaderValue::from_static("text/html; charset=utf-8"))
    );
    let root_body = collect_body_bytes(root_response.into_body(), "read root body").await;
    assert_eq!(root_body, &index_bytes[..]);

    let manifest_value = site_manifest_json(state.clone(), "taira.sora.org", "site manifest").await;
    assert_value_str(&manifest_value, "hostname", "taira.sora.org");
    assert_file_page(&manifest_value, 2, 2, DEFAULT_LIST_LIMIT as u64, false);

    let capped_manifest_response = handle_get_sorafs_site_manifest(
        State(state.clone()),
        site_host_headers("taira.sora.org"),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    assert_eq!(capped_manifest_response.status(), StatusCode::OK);
    let capped_manifest_value =
        response_json(capped_manifest_response, "capped site manifest").await;
    assert_file_page(&capped_manifest_value, 2, 1, 1, true);

    let spa_response = handle_get_sorafs_site_path(
        State(state.clone()),
        site_host_headers("taira.sora.org"),
        Path("swap".to_owned()),
    )
    .await;
    assert_eq!(spa_response.status(), StatusCode::OK);
    let spa_body = collect_body_bytes(spa_response.into_body(), "read spa body").await;
    assert_eq!(spa_body, &index_bytes[..]);

    let asset_response = handle_get_sorafs_site_path(
        State(state.clone()),
        site_host_headers("taira.sora.org"),
        Path("assets/app.js".to_owned()),
    )
    .await;
    assert_eq!(asset_response.status(), StatusCode::OK);
    assert_eq!(
        asset_response.headers().get(header::CONTENT_TYPE),
        Some(&HeaderValue::from_static("text/javascript; charset=utf-8"))
    );
    let asset_body = collect_body_bytes(asset_response.into_body(), "read asset body").await;
    assert_eq!(asset_body, &asset_bytes[..]);

    let mut range_headers = site_host_headers("taira.sora.org");
    range_headers.insert(header::RANGE, HeaderValue::from_static("bytes=1-4"));
    let range_response = handle_get_sorafs_site_path(
        State(state.clone()),
        range_headers,
        Path("assets/app.js".to_owned()),
    )
    .await;
    assert_eq!(range_response.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        range_response.headers().get(header::CONTENT_RANGE),
        Some(
            &HeaderValue::from_str(&format!("bytes 1-4/{}", asset_bytes.len()))
                .expect("content range")
        )
    );
    let range_body = collect_body_bytes(range_response.into_body(), "read ranged asset body").await;
    assert_eq!(range_body, &asset_bytes[1..=4]);

    let cid_lookup = handle_get_sorafs_cid_lookup(
        State(state.clone()),
        Path(content_cid.clone()),
        axum::extract::RawQuery(None),
    )
    .await;
    let cid_lookup_value = ok_json(cid_lookup, "CID lookup").await;
    assert_value_str(&cid_lookup_value, "content_cid", content_cid.as_str());
    assert_file_page(&cid_lookup_value, 2, 2, DEFAULT_LIST_LIMIT as u64, false);
    assert!(cid_lookup_value.get("moderation").is_none());

    let capped_cid_lookup = handle_get_sorafs_cid_lookup(
        State(state.clone()),
        Path(content_cid.clone()),
        axum::extract::RawQuery(Some("limit=1".to_owned())),
    )
    .await;
    let capped_cid_lookup_value = ok_json(capped_cid_lookup, "capped CID lookup").await;
    assert_file_page(&capped_cid_lookup_value, 2, 1, 1, true);

    let cid_headers = site_host_headers(&format!("{content_cid}.sorafs.taira.sora.org"));
    let cid_root = handle_get_sorafs_cid_root(
        State(state.clone()),
        cid_headers.clone(),
        format!("/sorafs/cid/{content_cid}")
            .parse::<Uri>()
            .expect("cid root uri"),
        Path(content_cid.clone()),
    )
    .await;
    assert_eq!(cid_root.status(), StatusCode::OK);
    let cid_root_body = collect_body_bytes(cid_root.into_body(), "read cid root body").await;
    assert_eq!(cid_root_body, &index_bytes[..]);

    let cid_asset = handle_get_sorafs_cid_path(
        State(state.clone()),
        cid_headers,
        format!("/sorafs/cid/{content_cid}/assets/app.js")
            .parse::<Uri>()
            .expect("cid asset uri"),
        Path((content_cid.clone(), "assets/app.js".to_owned())),
    )
    .await;
    assert_eq!(cid_asset.status(), StatusCode::OK);
    assert_eq!(
        header_text(
            cid_asset.headers(),
            HeaderName::from_static(HEADER_SORA_CONTENT_CID)
        ),
        Some(content_cid.as_str())
    );
    assert_eq!(
        cid_asset.headers().get(CACHE_CONTROL),
        Some(&HeaderValue::from_static(
            "public, max-age=31536000, immutable"
        ))
    );
}

#[tokio::test]
async fn site_binding_prefers_authoritative_soracloud_app_state() {
    let old_index_bytes = b"<!doctype html><title>Old</title>";
    let new_index_bytes = b"<!doctype html><title>Authoritative</title>";
    let (node, _dir, old_manifest, new_manifest) =
        dual_site_fixture(0xD6, old_index_bytes, 0xE6, new_index_bytes);
    let new_content_cid = encode_content_cid(&new_manifest.root_cid);
    let new_manifest_digest_hex = hex::encode(
        new_manifest
            .digest()
            .expect("new manifest digest")
            .as_bytes(),
    );

    let site_bindings = taira_site_binding(&old_manifest);

    let bundle = fixture_public_service_bundle("2026.04.0", "taira.sora.org");
    let config_value = norito::json!({
        "schema_version": APP_STATIC_SITE_BINDING_SCHEMA_VERSION_V1,
        "hostname": "taira.sora.org",
        "mount_path": "/",
        "index_document": "index.html",
        "spa_fallback": true,
        "manifest_digest_hex": new_manifest_digest_hex,
    });
    let world = world_with_service_deployment(
        bundle,
        1,
        BTreeMap::from([(
            APP_STATIC_SITE_CONFIG_NAME.to_owned(),
            SoraServiceConfigEntryV1 {
                schema_version: SORA_SERVICE_CONFIG_ENTRY_VERSION_V1,
                config_name: APP_STATIC_SITE_CONFIG_NAME.to_owned(),
                value_hash: Hash::new(
                    norito::json::to_vec(&config_value).expect("config value should encode"),
                ),
                value_json: Json::from(config_value),
                last_update_sequence: 42,
            },
        )]),
    );

    let app = mk_app_state_for_tests_with_world(world);
    let mut inner = unique_app_state(app);
    inner.sorafs_node = node;
    inner.sorafs_site_bindings = Some(site_bindings);
    let state = Arc::new(inner);

    let root_body = site_root_body(
        state.clone(),
        "taira.sora.org",
        "read authoritative root body",
    )
    .await;
    assert_eq!(root_body, &new_index_bytes[..]);

    let manifest_value =
        site_manifest_json(state, "taira.sora.org", "read authoritative manifest body").await;
    assert_value_str(&manifest_value, "content_cid", new_content_cid.as_str());
}

#[tokio::test]
async fn authoritative_root_ignores_public_services_without_static_site_binding_config() {
    let old_index_bytes = b"<!doctype html><title>Old site</title>";
    let new_index_bytes = b"<!doctype html><title>Unbound service</title>";
    let (node, _dir, old_manifest, _new_manifest) =
        dual_site_fixture(0xD7, old_index_bytes, 0xE7, new_index_bytes);
    let old_content_cid = encode_content_cid(&old_manifest.root_cid);
    let site_bindings = taira_site_binding(&old_manifest);

    let bundle = fixture_public_service_bundle("2026.04.1", "taira.sora.org");
    let world = world_with_service_deployment(bundle, 0, BTreeMap::new());

    let app = mk_app_state_for_tests_with_world(world);
    let mut inner = unique_app_state(app);
    inner.sorafs_node = node;
    inner.sorafs_site_bindings = Some(site_bindings);
    let state = Arc::new(inner);

    let root_body = site_root_body(state.clone(), "taira.sora.org", "read root body").await;
    assert_eq!(root_body, &old_index_bytes[..]);

    let manifest_value = site_manifest_json(state, "taira.sora.org", "read manifest body").await;
    assert_value_str(&manifest_value, "content_cid", old_content_cid.as_str());
}

#[tokio::test]
async fn cid_host_serves_manifest_and_spa_fallback() {
    let index_bytes = b"<!doctype html><title>CID host</title>";
    let asset_bytes = b"console.log('cid-host');";
    let (plan, payload) = two_file_site_plan(index_bytes, asset_bytes);
    let (mut inner, _dir, _manifest, content_cid) = ingested_site_fixture(0xD5, &plan, &payload);
    let cid_host = format!("{content_cid}.sorafs.taira.sora.org");
    enable_taira_cid_hosting(&mut inner);
    inner
        .sorafs_gateway_config
        .untrusted_hosting
        .cid_host_suffixes
        .live = "sorafs.sora.org".to_owned();
    let state = Arc::new(inner);

    let root_body = site_root_body(state.clone(), &cid_host, "read cid host root body").await;
    assert_eq!(root_body, &index_bytes[..]);

    let manifest_value =
        site_manifest_json(state.clone(), &cid_host, "read cid host manifest body").await;
    assert_json_str_fields(
        &manifest_value,
        &[
            ("hostname", cid_host.as_str()),
            ("index_document", "index.html"),
        ],
    );
    assert_eq!(manifest_value.get("spa_fallback").json_bool(), Some(true));

    let spa_response = handle_get_sorafs_site_path(
        State(state.clone()),
        site_host_headers(&cid_host),
        Path("swap/ton/usdt".to_owned()),
    )
    .await;
    assert_eq!(spa_response.status(), StatusCode::OK);
    let spa_body = collect_body_bytes(spa_response.into_body(), "read cid host spa body").await;
    assert_eq!(spa_body, &index_bytes[..]);

    let asset_response = handle_get_sorafs_site_path(
        State(state),
        site_host_headers(&cid_host),
        Path("assets/app.js".to_owned()),
    )
    .await;
    assert_eq!(asset_response.status(), StatusCode::OK);
    let asset_body =
        collect_body_bytes(asset_response.into_body(), "read cid host asset body").await;
    assert_eq!(asset_body, &asset_bytes[..]);
}

#[tokio::test]
async fn cid_host_rejects_invalid_cid_label() {
    let app = mk_app_state_for_tests();
    let mut inner = unique_app_state(app);
    let (node, _dir) = sorafs_node_with_temp_storage();
    inner.sorafs_node = node;
    enable_taira_cid_hosting(&mut inner);
    let state = Arc::new(inner);

    let headers = site_host_headers("notacid.sorafs.taira.sora.org");
    let response = handle_get_sorafs_site_root(State(state), headers).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn cid_path_gateway_redirects_browser_navigation_to_canonical_host() {
    let index_bytes = b"<!doctype html><title>Redirected</title>";
    let (plan, payload) = single_file_site_plan(index_bytes);
    let (mut inner, _dir, _manifest, content_cid) = ingested_site_fixture(0xD7, &plan, &payload);
    enable_taira_path_gateway_redirect(&mut inner);
    let state = Arc::new(inner);

    let mut headers = site_host_headers("taira.sora.org");
    headers.insert(header::ACCEPT, HeaderValue::from_static("text/html"));
    let response = handle_get_sorafs_cid_path(
        State(state),
        headers,
        format!("/sorafs/cid/{content_cid}/swap/ton/usdt?x=1")
            .parse::<Uri>()
            .expect("browser redirect uri"),
        Path((content_cid.clone(), "swap/ton/usdt".to_owned())),
    )
    .await;
    assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
    assert_eq!(
        response.headers().get(header::LOCATION),
        Some(
            &HeaderValue::from_str(&format!(
                "https://{content_cid}.sorafs.taira.sora.org/swap/ton/usdt?x=1"
            ))
            .expect("redirect header")
        )
    );
}

#[tokio::test]
async fn cid_path_gateway_redirects_active_non_browser_content_to_isolated_origin() {
    let asset_bytes = b"console.log('path-gateway');";
    let png_bytes = b"\x89PNG\r\n\x1a\npassive";
    let (plan, payload) = CarBuildPlan::from_files_with_profile(
        vec![
            FileEntry {
                path: vec!["assets".to_owned(), "app.js".to_owned()],
                data: asset_bytes.to_vec(),
            },
            FileEntry {
                path: vec!["assets".to_owned(), "logo.png".to_owned()],
                data: png_bytes.to_vec(),
            },
            FileEntry {
                path: vec!["index.html".to_owned()],
                data: b"<!doctype html><title>Path gateway</title>".to_vec(),
            },
        ],
        sorafs_chunker::ChunkProfile::DEFAULT,
    )
    .expect("directory plan");
    let (mut inner, _dir, _manifest, content_cid) = ingested_site_fixture(0xD8, &plan, &payload);
    enable_taira_path_gateway_redirect(&mut inner);
    let state = Arc::new(inner);

    let mut headers = site_host_headers("taira.sora.org");
    headers.insert(header::ACCEPT, HeaderValue::from_static("application/json"));
    let response = handle_get_sorafs_cid_path(
        State(state.clone()),
        headers.clone(),
        format!("/sorafs/cid/{content_cid}/assets/app.js")
            .parse::<Uri>()
            .expect("non-browser uri"),
        Path((content_cid.clone(), "assets/app.js".to_owned())),
    )
    .await;
    assert_eq!(response.status(), StatusCode::PERMANENT_REDIRECT);
    assert_eq!(
        response.headers().get(header::LOCATION),
        Some(
            &HeaderValue::from_str(&format!(
                "https://{content_cid}.sorafs.taira.sora.org/assets/app.js"
            ))
            .expect("redirect header")
        )
    );

    let passive = handle_get_sorafs_cid_path(
        State(state),
        headers,
        format!("/sorafs/cid/{content_cid}/assets/logo.png")
            .parse::<Uri>()
            .expect("passive asset uri"),
        Path((content_cid, "assets/logo.png".to_owned())),
    )
    .await;
    assert_eq!(passive.status(), StatusCode::OK);
    assert!(passive.headers().get(header::LOCATION).is_none());
    assert_eq!(
        passive.headers().get("x-content-type-options"),
        Some(&HeaderValue::from_static("nosniff"))
    );
    let passive_body = collect_body_bytes(passive.into_body(), "read passive asset body").await;
    assert_eq!(passive_body, &png_bytes[..]);
}

#[tokio::test]
async fn cid_gateway_prefers_site_manifest_when_same_cid_has_blob_and_site_variants() {
    let app = mk_app_state_for_tests();
    let mut inner = unique_app_state(app);
    let (node, _dir) = sorafs_node_with_temp_storage();

    let index_bytes = b"<!doctype html><title>Preferred site</title>";
    let asset_bytes = b"console.log('preferred-site');";
    let (site_plan, payload) = two_file_site_plan(index_bytes, asset_bytes);

    let blob_manifest = manifest_for_payload(0xD6, &payload);
    let site_manifest = manifest_for_payload(0xD6, &payload);
    let content_cid = encode_content_cid(&site_manifest.root_cid);

    let blob_plan = CarBuildPlan::single_file(&payload).expect("single-file plan");
    let mut blob_reader = payload.as_slice();
    node.ingest_manifest(&blob_manifest, &blob_plan, &mut blob_reader)
        .expect("ingest blob manifest");

    inner.sorafs_node = node;
    enable_taira_cid_hosting(&mut inner);
    let state = Arc::new(inner);
    let mut site_reader = payload.as_slice();
    state
        .sorafs_node
        .ingest_manifest(&site_manifest, &site_plan, &mut site_reader)
        .expect("provider-internal site fixture ingest");

    let cid_headers = site_host_headers(&format!("{content_cid}.sorafs.taira.sora.org"));
    let cid_root = handle_get_sorafs_cid_root(
        State(state.clone()),
        cid_headers,
        format!("/sorafs/cid/{content_cid}")
            .parse::<Uri>()
            .expect("preferred cid root uri"),
        Path(content_cid.clone()),
    )
    .await;
    assert_eq!(cid_root.status(), StatusCode::OK);
    let cid_root_body = collect_body_bytes(cid_root.into_body(), "read cid root body").await;
    assert_eq!(cid_root_body, &index_bytes[..]);

    let cid_lookup = handle_get_sorafs_cid_lookup(
        State(state.clone()),
        Path(content_cid.clone()),
        axum::extract::RawQuery(None),
    )
    .await;
    let cid_lookup_value = ok_json(cid_lookup, "read cid lookup body").await;
    assert_value_str(&cid_lookup_value, "index_document", "index.html");
    assert_value_array_len(&cid_lookup_value, "files", 2);
    assert!(cid_lookup_value.get("moderation").is_none());
}

struct RemoteStorageServerFixture {
    server: tokio::task::JoinHandle<()>,
    remote_addr: SocketAddr,
    remote_origin: String,
    manifest_requests: Arc<AtomicUsize>,
    fetch_requests: Arc<AtomicUsize>,
}
