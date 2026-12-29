#[test]
#[allow(clippy::too_many_lines)]
fn sorafs_gateway_fetch_returns_manifest_and_car_verification() {
    use sorafs_car::multi_fetch::{ChunkReceipt, FetchOutcome, FetchProvider, ProviderReport};

    ensure_packed_struct_disabled();

    let payload_len = 32 * 1024;
    let payload: Vec<u8> = (0..payload_len)
        .map(|idx| u8::try_from(idx % 251).expect("payload byte fits in u8"))
        .collect();

    let plan =
        CarBuildPlan::single_file_with_profile(&payload, ChunkProfile::DEFAULT).expect("plan");
    let descriptor = chunker_registry::lookup_by_profile(
        ChunkProfile::DEFAULT,
        chunker_registry::DEFAULT_MULTIHASH_CODE,
    )
    .expect("lookup chunker profile");
    let chunker_handle = format!(
        "{}.{}@{}",
        descriptor.namespace, descriptor.name, descriptor.semver
    );

    let writer = CarWriter::new(&plan, &payload).expect("car writer");
    let car_stats = writer.write_to(std::io::sink()).expect("write car bytes");

    let manifest = ManifestBuilder::new()
        .root_cid(car_stats.root_cids[0].clone())
        .dag_codec(sorafs_manifest::DagCodecId(car_stats.dag_codec))
        .chunking_profile(ChunkingProfileV1::from_profile(
            plan.chunk_profile,
            chunker_registry::DEFAULT_MULTIHASH_CODE,
        ))
        .chunk_digest_sha3_256(sorafs_car::compute_chunk_plan_digest_sha3(&plan.chunks))
        .por_root(
            sorafs_car::compute_por_root(&payload, &plan)
                .expect("derive canonical fixture PoR root"),
        )
        .content_length(plan.content_length)
        .car_digest(car_stats.car_archive_digest.into())
        .car_size(car_stats.car_size)
        .pin_policy(PinPolicy {
            min_replicas: 1,
            storage_class: StorageClass::Hot,
            retention_epoch: 0,
        })
        .governance(GovernanceProofs {
            council_signatures: vec![CouncilSignature {
                signer: [0x11; 32],
                signature: vec![0x22; 64],
            }],
        })
        .build()
        .expect("manifest");
    let manifest_bytes = manifest.encode().expect("encode manifest");
    let manifest_digest = manifest.digest().expect("manifest digest");
    let manifest_id_hex = hex::encode(manifest_digest.as_bytes());
    let manifest_governance = manifest.governance.clone();
    let manifest_digest_copy = manifest_digest;

    let provider_id_hex = "aa".repeat(32);
    let stream_token_b64 = make_stream_token_b64(
        &manifest_id_hex,
        &provider_id_hex,
        &chunker_handle,
        u16::try_from(plan.chunks.len()).expect("chunk count fits in u16"),
    );

    let plan_json = chunk_fetch_plan_to_string(&plan).expect("serialize plan");
    let tempdir = tempdir().expect("tempdir");
    let norito_dir = tempdir.path().join("norito");
    let car_dir = tempdir.path().join("car");
    let scoreboard_path = tempdir.path().join("scoreboard").join("scoreboard.json");
    fs::create_dir_all(&norito_dir).expect("create norito directory");
    fs::create_dir_all(&car_dir).expect("create car directory");

    let options = JsGatewayFetchOptions {
        manifest_envelope_b64: None,
        manifest_cid_hex: None,
        cache_version: None,
        client_id: Some("ci-test".into()),
        telemetry_region: Some("ci-region".into()),
        rollout_phase: Some("canary".into()),
        max_peers: Some(2),
        retry_budget: Some(3),
        transport_policy: Some("soranet-first".into()),
        anonymity_policy: None,
        write_mode: None,
        local_proxy: Some(JsLocalProxyConfig {
            bind_addr: Some("127.0.0.1:0".into()),
            telemetry_label: Some("test-proxy".into()),
            guard_cache_key_hex: None,
            emit_browser_manifest: Some(true),
            proxy_mode: Some("bridge".into()),
            prewarm_circuits: Some(true),
            max_streams_per_circuit: Some(4),
            circuit_ttl_hint_secs: Some(180),
            norito_bridge: Some(JsProxyNoritoBridgeConfig {
                spool_dir: norito_dir.to_string_lossy().into_owned(),
                extension: Some("norito".into()),
            }),
            car_bridge: Some(JsProxyCarBridgeConfig {
                cache_dir: car_dir.to_string_lossy().into_owned(),
                extension: Some("car".into()),
                allow_zst: Some(false),
            }),
            kaigi_bridge: None,
        }),
        taikai_cache: None,
        scoreboard_out_path: Some(scoreboard_path.to_string_lossy().into_owned()),
        scoreboard_now_unix_secs: Some(JsU64(1_700_000_000)),
        scoreboard_telemetry_label: Some("ci-gateway".into()),
        scoreboard_allow_implicit_metadata: Some(true),
        allow_single_source_fallback: Some(false),
    };

    let manifest_bytes_clone = manifest_bytes.clone();
    let car_stats_clone = car_stats.clone();
    let payload_clone = payload.clone();
    let chunker_handle_clone = chunker_handle.clone();
    let override_guard = set_fetch_via_gateway_override(move |_, plan_override, _, _, _, _| {
        let provider = Arc::new(FetchProvider::new("alpha"));

        let chunk_specs = plan_override
            .try_chunk_fetch_specs()
            .expect("valid CAR plan");
        let mut chunks = Vec::with_capacity(chunk_specs.len());
        let mut receipts = Vec::with_capacity(chunk_specs.len());
        for spec in &chunk_specs {
            let offset = usize::try_from(spec.offset).expect("offset fits in usize");
            let length = usize::try_from(spec.length).expect("length fits in usize");
            let upper = offset
                .checked_add(length)
                .expect("chunk slice within payload bounds");
            assert!(
                upper <= payload_clone.len(),
                "chunk slice exceeds payload (offset={offset} length={length})"
            );
            let bytes = payload_clone[offset..upper].to_vec();
            chunks.push(bytes);
            receipts.push(ChunkReceipt {
                chunk_index: spec.chunk_index,
                provider: provider.id().clone(),
                attempts: 1,
                latency_ms: 12.5,
                bytes: spec.length,
            });
        }

        let outcome = FetchOutcome {
            chunks,
            chunk_receipts: receipts,
            provider_reports: vec![ProviderReport {
                provider: provider.clone(),
                successes: chunk_specs.len(),
                failures: 0,
                disabled: false,
            }],
        };

        let policy_report = PolicyReport {
            policy: AnonymityPolicy::GuardPq,
            effective_policy: AnonymityPolicy::GuardPq,
            total_candidates: 1,
            pq_candidates: 1,
            selected_soranet_total: 1,
            selected_pq: 1,
            status: PolicyStatus::Met,
            fallback_reason: None,
        };

        let mut manifest_car_digest = [0u8; 32];
        manifest_car_digest.copy_from_slice(car_stats_clone.car_archive_digest.as_bytes());

        let car_verification = GatewayCarVerification {
            manifest_digest: manifest_digest_copy,
            manifest_payload_digest: plan_override.payload_digest,
            manifest_content_length: plan_override.content_length,
            manifest_chunk_count: u64::try_from(chunk_specs.len())
                .expect("chunk count fits in u64"),
            manifest_car_digest,
            manifest_governance: manifest_governance.clone(),
            chunk_profile_handle: chunker_handle_clone.clone(),
            car_stats: car_stats_clone.clone(),
            por_leaf_count: 0,
        };

        let manifest_stub = BrowserExtensionManifest {
            version: 1,
            authority: "127.0.0.1:9000".into(),
            certificate_pem: BASE64.encode(&manifest_bytes_clone),
            cert_fingerprint_hex: Some("DEADBEEF".into()),
            alpn: Some("h3".into()),
            capabilities: vec!["raw-stream".into()],
            proxy_mode: ProxyMode::Bridge,
            session_id: Some("session".into()),
            telemetry_label: Some("test-proxy".into()),
            guard_cache_key_hex: None,
            circuit: None,
            guard_selection: None,
            route_hints: Vec::new(),
            cache_tagging: None,
            telemetry_v2: None,
        };

        Ok(FetchSession {
            outcome,
            policy_report,
            local_proxy_manifest: Some(manifest_stub),
            car_verification: Some(car_verification),
            taikai_cache_stats: None,
            taikai_cache_queue: None,
        })
    });

    let result = sorafs_gateway_fetch(
        manifest_id_hex.clone(),
        chunker_handle.clone(),
        plan_json,
        vec![JsGatewayProviderSpec {
            name: "alpha".to_string(),
            provider_id_hex: provider_id_hex.clone(),
            gateway_public_key_hex:
                "2152f8d19b791d24453242e15f2eab6cb7cffa7b6a5ed30097960e069881db12".to_owned(),
            base_url: "https://stub".into(),
            stream_token_b64,
            privacy_events_url: None,
        }],
        Some(options),
    )
    .expect("gateway fetch result");
    drop(override_guard);

    assert_eq!(result.manifest_id_hex, manifest_id_hex);
    assert_eq!(result.chunker_handle, chunker_handle);
    assert_eq!(
        usize::try_from(result.chunk_count).expect("chunk count fits in usize"),
        plan.chunks.len()
    );
    assert_eq!(result.payload.len(), payload.len());
    assert_eq!(result.payload.as_ref(), payload.as_slice());
    assert_eq!(result.telemetry_region.as_deref(), Some("ci-region"));

    let manifest_json = result
        .local_proxy_manifest_json
        .as_ref()
        .expect("local proxy manifest");
    let manifest_value: Value = json::from_str(manifest_json).expect("parse manifest json");
    let authority = manifest_value
        .get("authority")
        .and_then(Value::as_str)
        .expect("manifest authority");
    assert!(
        authority.starts_with("127.0.0.1:"),
        "expected loopback authority, got {authority}"
    );

    let verification = result
        .car_verification
        .expect("car verification should be present");
    assert_eq!(
        verification.manifest_digest_hex,
        hex::encode_upper(manifest_digest.as_bytes())
    );
    assert_eq!(
        verification.manifest_payload_digest_hex,
        hex::encode_upper(plan.payload_digest.as_bytes())
    );
    assert_eq!(verification.manifest_content_length.0, plan.content_length);
    assert_eq!(
        verification.manifest_chunk_count.0,
        u64::try_from(plan.chunks.len()).expect("chunk count fits in u64")
    );
    assert_eq!(verification.manifest_governance.council_signatures.len(), 1);
    assert_eq!(
        verification.car_archive.payload_digest_hex,
        hex::encode_upper(car_stats.car_payload_digest.as_bytes())
    );
    assert_eq!(verification.car_archive.size.0, car_stats.car_size);
}

fn sample_js_range_capability() -> JsRangeCapability {
    let profile = ChunkProfile::DEFAULT;
    JsRangeCapability {
        max_chunk_span: u32::try_from(profile.max_size).expect("chunk span fits in u32"),
        min_granularity: u32::try_from(profile.min_size).expect("granularity fits in u32"),
        supports_sparse_offsets: Some(true),
        requires_alignment: Some(false),
        supports_merkle_proof: Some(true),
    }
}

fn sample_js_stream_budget() -> JsStreamBudget {
    JsStreamBudget {
        max_in_flight: 4,
        max_bytes_per_sec: JsU64(5_000_000),
        burst_bytes: Some(JsU64(5_000_000)),
    }
}

fn sample_provider_metadata(name: &str, issued_at: u64) -> JsProviderMetadata {
    JsProviderMetadata {
        provider_id: Some(name.to_string()),
        profile_id: Some("sorafs.sf1@1.0.0".into()),
        profile_aliases: Some(vec![name.to_string()]),
        availability: Some("hot".into()),
        stake_amount: Some("1000000".into()),
        max_streams: Some(4),
        refresh_deadline: Some(JsU64(issued_at + 1_800)),
        expires_at: Some(JsU64(issued_at + 3_600)),
        ttl_secs: Some(JsU64(3_600)),
        allow_unknown_capabilities: Some(false),
        capability_names: Some(vec!["torii_gateway".into(), "chunk_range_fetch".into()]),
        rendezvous_topics: None,
        notes: Some(format!("{name} provider")),
        range_capability: Some(sample_js_range_capability()),
        stream_budget: Some(sample_js_stream_budget()),
        transport_hints: None,
    }
}

struct DaManifestFixture {
    manifest_bytes: Vec<u8>,
    payload: Vec<u8>,
    blob_hash: [u8; 32],
    chunk_root: [u8; 32],
    leaf_count: usize,
}

#[allow(clippy::too_many_lines)]
fn build_da_manifest_fixture() -> DaManifestFixture {
    let payload: Vec<u8> = (0..16 * 1024)
        .map(|idx| u8::try_from(idx % 197).expect("payload byte fits in u8"))
        .collect();
    let plan =
        CarBuildPlan::single_file_with_profile(&payload, ChunkProfile::DEFAULT).expect("plan");
    let mut store = ChunkStore::with_profile(plan.chunk_profile);
    let mut source = InMemoryPayload::new(&payload);
    store
        .ingest_plan_source(&plan, &mut source)
        .expect("ingest payload");
    let chunk_root = *store.por_tree().root();
    let blob_hash = *store.payload_digest().as_bytes();
    let shard_span = usize::from(
        ErasureProfile::default()
            .data_shards
            .saturating_add(ErasureProfile::default().parity_shards),
    );
    let chunk_commitments = plan
        .chunks
        .iter()
        .enumerate()
        .map(|(index, chunk)| {
            let chunk_index = u32::try_from(index).expect("chunk index must fit within u32 range");
            let stripe_id = u32::try_from(index / shard_span).expect("stripe index fits in u32");
            ChunkCommitment::new_with_role(
                chunk_index,
                chunk.offset,
                chunk.length,
                BlobDigest::new(chunk.digest),
                ChunkRole::Data,
                stripe_id,
            )
        })
        .collect();
    let manifest = DaManifestV1 {
        version: DaManifestV1::VERSION,
        client_blob_id: BlobDigest::from_hash(blake3::hash(b"client")),
        lane_id: LaneId::new(0),
        epoch: 0,
        blob_class: BlobClass::TaikaiSegment,
        codec: BlobCodec("application/octet-stream".into()),
        blob_hash: BlobDigest::new(blob_hash),
        chunk_root: BlobDigest::new(chunk_root),
        storage_ticket: StorageTicketId::from_hash(blake3::hash(b"ticket")),
        total_size: payload.len() as u64,
        chunk_size: plan
            .chunks
            .first()
            .map(|chunk| chunk.length)
            .expect("chunks present"),
        total_stripes: u32::try_from(
            plan.chunks
                .len()
                .div_ceil(usize::from(ErasureProfile::default().data_shards)),
        )
        .expect("stripe count fits in u32"),
        shards_per_stripe: u32::from(
            ErasureProfile::default()
                .data_shards
                .saturating_add(ErasureProfile::default().parity_shards),
        ),
        erasure_profile: ErasureProfile::default(),
        retention_policy: RetentionPolicy::default(),
        rent_quote: DaRentQuote::default(),
        chunks: chunk_commitments,
        ipa_commitment: BlobDigest::new(chunk_root),
        metadata: ExtraMetadata {
            items: vec![
                MetadataEntry::new(
                    "taikai.event_id",
                    b"demo-event".to_vec(),
                    MetadataVisibility::Public,
                ),
                MetadataEntry::new(
                    "taikai.stream_id",
                    b"demo-stream".to_vec(),
                    MetadataVisibility::Public,
                ),
                MetadataEntry::new(
                    "taikai.rendition_id",
                    b"demo-rendition".to_vec(),
                    MetadataVisibility::Public,
                ),
                MetadataEntry::new(
                    "taikai.segment.sequence",
                    b"1".to_vec(),
                    MetadataVisibility::Public,
                ),
            ],
        },
        issued_at_unix: 0,
    };
    let manifest_bytes = norito::to_bytes(&manifest).expect("encode manifest");
    DaManifestFixture {
        manifest_bytes,
        payload,
        blob_hash,
        chunk_root,
        leaf_count: store.por_tree().leaf_count(),
    }
}

fn unix_time_now() -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs())
}

#[test]
fn sorafs_multi_fetch_local_scoreboard_prefers_eligible_provider() {
    let tempdir = tempdir().expect("tempdir");
    let payload: Vec<u8> = (0..(4 * 1024_usize))
        .map(|idx| u8::try_from(idx % 211).expect("modulo fits in u8"))
        .collect();
    let alpha_path = tempdir.path().join("alpha.bin");
    let beta_path = tempdir.path().join("beta.bin");
    fs::write(&alpha_path, &payload).expect("write alpha payload");
    fs::write(&beta_path, &payload).expect("write beta payload");

    let plan =
        CarBuildPlan::single_file_with_profile(&payload, ChunkProfile::DEFAULT).expect("plan");
    let plan_json = chunk_fetch_plan_to_string(&plan).expect("serialize plan");

    let issued_at = unix_time_now().unwrap_or(1_700_000_000);
    let providers = vec![
        JsLocalProviderSpec {
            name: "alpha".to_owned(),
            path: alpha_path.to_string_lossy().into_owned(),
            max_concurrent: Some(1),
            weight: None,
            metadata: Some(sample_provider_metadata("alpha", issued_at)),
        },
        JsLocalProviderSpec {
            name: "beta".to_owned(),
            path: beta_path.to_string_lossy().into_owned(),
            max_concurrent: Some(1),
            weight: None,
            metadata: Some(sample_provider_metadata("beta", issued_at)),
        },
    ];

    let telemetry = vec![
        JsTelemetryEntry {
            provider_id: "alpha".into(),
            qos_score: Some(40.0),
            latency_p95_ms: Some(900.0),
            failure_rate_ewma: Some(0.3),
            token_health: Some(0.6),
            staking_weight: Some(0.8),
            reputation_score_bps: Some(3_500),
            penalty: Some(true),
            last_updated_unix: Some(JsU64(issued_at)),
        },
        JsTelemetryEntry {
            provider_id: "beta".into(),
            qos_score: Some(95.0),
            latency_p95_ms: Some(140.0),
            failure_rate_ewma: Some(0.05),
            token_health: Some(0.98),
            staking_weight: Some(1.2),
            reputation_score_bps: Some(9_200),
            penalty: Some(false),
            last_updated_unix: Some(JsU64(issued_at)),
        },
    ];

    let result = sorafs_multi_fetch_local(
        plan_json,
        providers,
        Some(JsMultiFetchOptions {
            use_scoreboard: Some(true),
            telemetry: Some(telemetry),
            return_scoreboard: Some(true),
            ..Default::default()
        }),
    )
    .expect("multi-fetch succeeds with scoreboard");

    assert_eq!(
        result.chunk_count as usize,
        plan.try_chunk_fetch_specs().expect("valid CAR plan").len()
    );
    assert_eq!(result.provider_reports.len(), 1);
    let beta_report = &result.provider_reports[0];
    assert_eq!(beta_report.provider, "beta");
    assert!(!beta_report.disabled);
    assert!(
        result
            .chunk_receipts
            .iter()
            .all(|receipt| receipt.provider == "beta")
    );

    let scoreboard = result
        .scoreboard
        .expect("scoreboard entries should be returned");
    assert!(
        scoreboard
            .iter()
            .any(|entry| entry.alias == "beta" && entry.eligibility == "eligible")
    );
    assert!(scoreboard.iter().any(|entry| entry.alias == "alpha"
        && entry.eligibility.to_ascii_lowercase().contains("penalty")));
}

#[test]
fn sorafs_multi_fetch_local_policy_denies_provider() {
    let tempdir = tempdir().expect("tempdir");
    let payload: Vec<u8> = (0..(4 * 1024_usize))
        .map(|idx| u8::try_from(idx % 197).expect("modulo fits in u8"))
        .collect();
    let alpha_path = tempdir.path().join("alpha.bin");
    let beta_path = tempdir.path().join("beta.bin");
    fs::write(&alpha_path, &payload).expect("write alpha payload");
    fs::write(&beta_path, &payload).expect("write beta payload");

    let plan =
        CarBuildPlan::single_file_with_profile(&payload, ChunkProfile::DEFAULT).expect("plan");
    let plan_json = chunk_fetch_plan_to_string(&plan).expect("serialize plan");

    let providers = vec![
        JsLocalProviderSpec {
            name: "alpha".to_owned(),
            path: alpha_path.to_string_lossy().into_owned(),
            max_concurrent: Some(1),
            weight: None,
            metadata: None,
        },
        JsLocalProviderSpec {
            name: "beta".to_owned(),
            path: beta_path.to_string_lossy().into_owned(),
            max_concurrent: Some(1),
            weight: None,
            metadata: None,
        },
    ];

    let result = sorafs_multi_fetch_local(
        plan_json,
        providers,
        Some(JsMultiFetchOptions {
            deny_providers: Some(vec!["alpha".into()]),
            ..Default::default()
        }),
    )
    .expect("multi-fetch succeeds with deny policy");

    assert_eq!(result.provider_reports.len(), 2);
    let alpha_report = result
        .provider_reports
        .iter()
        .find(|report| report.provider == "alpha")
        .expect("alpha report present");
    assert_eq!(alpha_report.successes, 0);
    assert_eq!(alpha_report.failures, 0);
    let beta_report = result
        .provider_reports
        .iter()
        .find(|report| report.provider == "beta")
        .expect("beta report present");
    assert_eq!(
        beta_report.successes as usize,
        plan.try_chunk_fetch_specs().expect("valid CAR plan").len()
    );
    assert!(!beta_report.disabled);
    assert!(
        result
            .chunk_receipts
            .iter()
            .all(|receipt| receipt.provider == "beta")
    );
}

#[test]
fn transfer_asset_instruction_json_roundtrip() {
    let source_account = sample_account("wonderland");
    let destination = sample_account("wonderland");
    let asset_definition: AssetDefinitionId = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let asset_id = AssetId::new(asset_definition, source_account.clone());

    let transfer_box: TransferBox = Transfer::asset_quantity(
        asset_id,
        Quantity::from_str("25").expect("valid quantity"),
        destination,
    )
    .into();
    let instruction = InstructionBox::from(transfer_box);

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize instruction to json");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Transfer"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize instruction from json");
    assert_eq!(reconstructed, instruction);
}

#[test]
#[allow(clippy::too_many_lines)] // End-to-end JSON roundtrip coverage is easier to read as one consolidated case table.
fn rwa_instruction_json_roundtrip() {
    disable_packed_struct_once();
    let source_account = sample_account("wonderland");
    let destination = sample_account("wonderland");
    let rwa_id = sample_rwa_id("commodities", 0x31);
    let parent = RwaParentRef::new(
        sample_rwa_id("commodities", 0x32),
        Quantity::from_str("1.25").expect("valid quantity"),
    );
    let controls = RwaControlPolicy {
        controller_accounts: vec![source_account.clone()],
        controller_roles: Vec::new(),
        freeze_enabled: true,
        hold_enabled: true,
        force_transfer_enabled: true,
        redeem_enabled: false,
    };
    let new_rwa = NewRwa::new(
        DomainId::try_new("commodities", "universal").expect("valid domain id"),
        Quantity::from_str("10.5").expect("valid quantity"),
        iroha_primitives::numeric::NumericSpec::fractional(1),
        "vault-cert-001".to_owned(),
        Some(Name::from_str("Active").expect("valid status")),
        Metadata::default(),
        vec![parent.clone()],
        controls.clone(),
    );
    let cases = vec![
        norito_json!({
            "RegisterRwa": norito_json!({
                "rwa": new_rwa_to_json(&new_rwa).expect("render new rwa"),
            })
        }),
        norito_json!({
            "TransferRwa": norito_json!({
                "source": source_account.canonical_i105().expect("canonical I105 source"),
                "rwa": rwa_id.to_string(),
                "quantity": Quantity::from_str("2.5").expect("valid quantity"),
                "destination": destination
                    .canonical_i105()
                    .expect("canonical I105 destination"),
            })
        }),
        norito_json!({
            "MergeRwas": norito_json!({
                "parents": rwa_parent_refs_to_json(std::slice::from_ref(&parent)),
                "primary_reference": "blend-001".to_owned(),
                "status": Value::Null,
                "metadata": Metadata::default(),
            })
        }),
        norito_json!({
            "RedeemRwa": norito_json!({
                "rwa": rwa_id.to_string(),
                "quantity": Quantity::from_str("1").expect("valid quantity"),
            })
        }),
        norito_json!({ "FreezeRwa": norito_json!({ "rwa": rwa_id.to_string() }) }),
        norito_json!({ "UnfreezeRwa": norito_json!({ "rwa": rwa_id.to_string() }) }),
        norito_json!({
            "HoldRwa": norito_json!({
                "rwa": rwa_id.to_string(),
                "quantity": Quantity::from_str("0.5").expect("valid quantity"),
            })
        }),
        norito_json!({
            "ReleaseRwa": norito_json!({
                "rwa": rwa_id.to_string(),
                "quantity": Quantity::from_str("0.25").expect("valid quantity"),
            })
        }),
        norito_json!({
            "ForceTransferRwa": norito_json!({
                "rwa": rwa_id.to_string(),
                "quantity": Quantity::from_str("1.5").expect("valid quantity"),
                "destination": destination
                    .canonical_i105()
                    .expect("canonical I105 destination"),
            })
        }),
        norito_json!({
            "SetRwaControls": norito_json!({
                "rwa": rwa_id.to_string(),
                "controls": controls.clone(),
            })
        }),
        norito_json!({
            "SetRwaKeyValue": norito_json!({
                "rwa": rwa_id.to_string(),
                "key": Name::from_str("grade").expect("valid key"),
                "value": norito_json!({
                    "origin": "AE",
                    "score": Numeric::from_str("9").expect("valid numeric"),
                }),
            })
        }),
        norito_json!({
            "RemoveRwaKeyValue": norito_json!({
                "rwa": rwa_id.to_string(),
                "key": Name::from_str("grade").expect("valid key"),
            })
        }),
    ];

    for json_value in cases {
        let instruction =
            value_to_instruction(json_value.clone()).expect("deserialize RWA instruction");
        let rendered = instruction_to_json_value(&instruction).expect("serialize RWA instruction");
        assert_eq!(rendered, json_value);
    }

    let negative = norito_json!({
        "TransferRwa": norito_json!({
            "source": source_account.canonical_i105().expect("canonical I105 source"),
            "rwa": rwa_id.to_string(),
            "quantity": "-1",
            "destination": destination
                .canonical_i105()
                .expect("canonical I105 destination"),
        })
    });
    assert!(
        value_to_instruction(negative).is_err(),
        "RWA instructions must reject negative signed quantity payloads"
    );
}

#[test]
fn rwa_instruction_json_rejects_non_quantity_spellings() {
    disable_packed_struct_once();
    let rwa_id = sample_rwa_id("commodities", 0x41);
    let parent_rwa_id = sample_rwa_id("commodities", 0x42);
    let invalid_quantities = [
        "-1".to_owned(),
        "1.0".to_owned(),
        "+1".to_owned(),
        "01".to_owned(),
        format!("0.{}1", "0".repeat(28)),
    ];

    for quantity in invalid_quantities {
        let instruction = norito_json!({
            "RedeemRwa": norito_json!({
                "rwa": rwa_id.to_string(),
                "quantity": quantity.clone(),
            })
        });
        assert!(
            value_to_instruction(instruction).is_err(),
            "RWA instruction must reject invalid quantity spelling {quantity:?}",
        );

        let parent = norito_json!({
            "rwa": parent_rwa_id.to_string(),
            "quantity": quantity.clone(),
        });
        assert!(
            parse_rwa_parent_refs_value(
                json::Value::Array(vec![parent]),
                "RegisterRwa.rwa.parents",
            )
            .is_err(),
            "RWA parent must reject invalid quantity spelling {quantity:?}",
        );
    }
}

#[test]
fn kaigi_join_instruction_json_roundtrip() {
    disable_packed_struct_once();
    let mut call_id = json::Map::new();
    call_id.insert("domain_id".into(), Value::String("wonderland.sora".into()));
    call_id.insert("call_name".into(), Value::String("weekly-sync".into()));

    let mut commitment = json::Map::new();
    commitment.insert("commitment".into(), Value::String(hash_literal(0x11)));
    commitment.insert("alias_tag".into(), Value::String("alice".into()));

    let mut nullifier = json::Map::new();
    nullifier.insert("digest".into(), Value::String(hash_literal(0x22)));
    nullifier.insert("issued_at_ms".into(), Value::Number(json::Number::U64(99)));

    let participant = sample_account("wonderland");

    let mut join = json::Map::new();
    join.insert("call_id".into(), Value::Object(call_id));
    join.insert(
        "participant".into(),
        Value::String(account_json_literal(&participant)),
    );
    join.insert("commitment".into(), Value::Object(commitment));
    join.insert("nullifier".into(), Value::Object(nullifier));
    join.insert("roster_root".into(), Value::String(hash_literal(0x33)));
    join.insert("proof".into(), Value::String("qrvM".into()));

    let mut kaigi = json::Map::new();
    kaigi.insert("JoinKaigi".into(), Value::Object(join));

    let mut outer = json::Map::new();
    outer.insert("Kaigi".into(), Value::Object(kaigi));
    let json_value = Value::Object(outer);

    let instruction = value_to_instruction(json_value.clone()).expect("parse join json");
    let bytes = norito::to_bytes(&instruction).expect("encode join json");
    let decoded: InstructionBox = decode_from_bytes(&bytes).expect("decode join instruction");
    let rendered = instruction_to_json_value(&decoded).expect("render join json");
    assert_eq!(rendered, json_value);
}

#[test]
fn mint_trigger_instruction_json_roundtrip() {
    let trigger_id: TriggerId = "notify-users".parse().expect("valid trigger id");

    let mint_box: MintBox = Mint::trigger_repetitions(3, trigger_id.clone()).into();
    let instruction = InstructionBox::from(mint_box);

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize instruction to json");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Mint"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize instruction from json");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn transfer_domain_instruction_json_roundtrip() {
    let source_account = sample_account("wonderland");
    let destination = sample_account("wonderland");
    let domain_id: DomainId =
        DomainId::try_new("wonderland", "universal").expect("valid domain id");

    let transfer_box: TransferBox = Transfer::domain(
        source_account.clone(),
        domain_id.clone(),
        destination.clone(),
    )
    .into();
    let instruction = InstructionBox::from(transfer_box);

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize instruction to json");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Transfer"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize instruction from json");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn register_peer_instruction_json_roundtrip() {
    let keypair = KeyPair::random();
    let peer_id = PeerId::from(keypair.public_key().clone());
    let register = RegisterPeerWithPop::new(peer_id.clone(), vec![0xAA, 0xBB]);
    let instruction = InstructionBox::from(RegisterBox::Peer(register));

    let json_value = instruction_to_json_value(&instruction).expect("serialize register peer");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Register"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize register peer");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn register_nft_instruction_json_roundtrip() {
    let nft_id: NftId = "collectible$wonderland".parse().expect("valid nft id");

    let mut nft_fields = json::Map::new();
    nft_fields.insert(
        "id".to_owned(),
        json::to_value(&nft_id).expect("serialize nft id"),
    );
    nft_fields.insert(
        "content".to_owned(),
        json::to_value(&Metadata::default()).expect("serialize metadata"),
    );
    let mut register_map = json::Map::new();
    register_map.insert("Nft".to_owned(), json::Value::Object(nft_fields));

    let mut outer = json::Map::new();
    outer.insert("Register".to_owned(), json::Value::Object(register_map));
    let json_value = json::Value::Object(outer);

    let instruction =
        value_to_instruction(json_value.clone()).expect("parse register nft instruction");
    let rendered =
        instruction_to_json_value(&instruction).expect("render register nft instruction");
    assert_eq!(rendered, json_value);
}

#[test]
fn unregister_peer_instruction_json_roundtrip() {
    let keypair = KeyPair::random();
    let peer_id = PeerId::from(keypair.public_key().clone());
    let unregister = Unregister::<Peer>::peer(peer_id);
    let instruction = InstructionBox::from(UnregisterBox::Peer(unregister));

    let json_value = instruction_to_json_value(&instruction).expect("serialize unregister peer");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Unregister"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize unregister peer");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn transfer_nft_instruction_json_roundtrip() {
    let source_account = sample_account("wonderland");
    let destination = sample_account("wonderland");
    let nft_id: NftId = "dragon$wonderland".parse().expect("valid nft id");

    let transfer_box: TransferBox =
        Transfer::nft(source_account.clone(), nft_id.clone(), destination.clone()).into();
    let instruction = InstructionBox::from(transfer_box);

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize instruction to json");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Transfer"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize instruction from json");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn create_kaigi_instruction_json_roundtrip() {
    let host = sample_account("wonderland");
    let relay = sample_account("wonderland");
    let call_id = sample_kaigi_id("wonderland", "weekly-sync");
    let manifest = KaigiRelayManifest {
        hops: vec![KaigiRelayHop {
            relay_id: relay.clone(),
            hpke_public_key: vec![0x01, 0x02, 0x03, 0x04],
            weight: 7,
        }],
        expiry_ms: 1_700_000_500_000,
    };
    let call = NewKaigi {
        id: call_id.clone(),
        host: host.clone(),
        title: Some("Weekly Sync".to_owned()),
        description: Some("Roadmap alignment".to_owned()),
        max_participants: Some(16),
        gas_rate_per_minute: 120,
        metadata: Metadata::default(),
        scheduled_start_ms: Some(1_700_000_000_000),
        billing_account: Some(host.clone()),
        privacy_mode: KaigiPrivacyMode::Transparent,
        room_policy: KaigiRoomPolicy::Authenticated,
        relay_manifest: Some(manifest),
    };
    let commitment = KaigiParticipantCommitment {
        commitment: Hash::new(b"commitment::host"),
        alias_tag: Some("host".to_owned()),
    };
    let nullifier = KaigiParticipantNullifier {
        digest: Hash::new(b"nullifier::host"),
        issued_at_ms: 7,
    };
    let instruction: InstructionBox = Box::new(CreateKaigi {
        call,
        commitment: Some(commitment),
        nullifier: Some(nullifier),
        roster_root: Some(Hash::new(b"roster-root")),
        proof: Some(vec![0xFA, 0xCE]),
    })
    .into_instruction_box();

    let json_value = instruction_to_json_value(&instruction).expect("serialize Kaigi instruction");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Kaigi"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize Kaigi instruction");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn join_kaigi_instruction_json_roundtrip() {
    disable_packed_struct_once();
    let call_id = sample_kaigi_id("wonderland", "weekly-sync");
    let participant = sample_account("wonderland");
    let commitment = KaigiParticipantCommitment {
        commitment: Hash::new(b"commitment::alice"),
        alias_tag: Some("alice".to_owned()),
    };
    let nullifier = KaigiParticipantNullifier {
        digest: Hash::new(b"nullifier::alice"),
        issued_at_ms: 42,
    };
    let roster_root = Hash::new(b"roster-root");
    let proof = vec![0xCA, 0xFE, 0xBA, 0xBE];
    let join = JoinKaigi {
        call_id: call_id.clone(),
        participant: participant.clone(),
        commitment: Some(commitment),
        nullifier: Some(nullifier),
        roster_root: Some(roster_root),
        proof: Some(proof),
    };
    let instruction: InstructionBox = Box::new(join).into_instruction_box();

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize Kaigi join instruction");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Kaigi"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize Kaigi join instruction");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn join_kaigi_instruction_norito_roundtrip_from_json() {
    disable_packed_struct_once();
    let participant = account_json_literal(&sample_account("wonderland"));
    let payload = r#"{
        "Kaigi": {
            "JoinKaigi": {
                "call_id": {
                    "domain_id": "wonderland.sora",
                    "call_name": "weekly-sync"
                },
                "participant": "__PARTICIPANT__",
                "commitment": {
                    "commitment": "hash:1111111111111111111111111111111111111111111111111111111111111111#4667",
                    "alias_tag": null
                },
                "nullifier": {
                    "digest": "hash:2222222222222222222222222222222222222222222222222222222222222223#F3BF",
                    "issued_at_ms": 1700000000000
                },
                "roster_root": "hash:3333333333333333333333333333333333333333333333333333333333333333#70D6",
                "proof": "qrvM"
            }
        }
    }"#;
    let payload = payload.replace("__PARTICIPANT__", &participant);

    let instruction =
        instruction_from_json(&payload).expect("builder JSON must translate into instruction");
    if let Some(join) = instruction.as_any().downcast_ref::<JoinKaigi>() {
        assert!(
            join.commitment().is_some(),
            "JSON builder should supply a commitment"
        );
        assert!(
            join.nullifier().is_some(),
            "JSON builder should supply a nullifier"
        );
        assert!(
            join.roster_root().is_some(),
            "JSON builder should supply a roster root"
        );
    } else {
        panic!("expected JoinKaigi instruction");
    }
    let encoded = norito::to_bytes(&instruction).expect("encoding JoinKaigi instruction to bytes");
    let decoded: InstructionBox =
        decode_from_bytes(&encoded).expect("deserialize JoinKaigi instruction");
    assert_eq!(decoded, instruction);
}

#[test]
fn leave_kaigi_instruction_json_roundtrip() {
    let call_id = sample_kaigi_id("wonderland", "weekly-sync");
    let participant = sample_account("wonderland");
    let commitment = KaigiParticipantCommitment {
        commitment: Hash::new(b"commitment::leave"),
        alias_tag: None,
    };
    let nullifier = KaigiParticipantNullifier {
        digest: Hash::new(b"nullifier::leave"),
        issued_at_ms: 84,
    };
    let roster_root = Hash::new(b"leave-root");
    let proof = vec![0xDE, 0xAD];
    let leave = LeaveKaigi {
        call_id: call_id.clone(),
        participant: participant.clone(),
        commitment: Some(commitment),
        nullifier: Some(nullifier),
        roster_root: Some(roster_root),
        proof: Some(proof),
    };
    let instruction: InstructionBox = Box::new(leave).into_instruction_box();

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize Kaigi leave instruction");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Kaigi"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize Kaigi leave instruction");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn end_kaigi_instruction_json_roundtrip() {
    let call_id = sample_kaigi_id("wonderland", "weekly-sync");
    let commitment = KaigiParticipantCommitment {
        commitment: Hash::new(b"commitment::host"),
        alias_tag: Some("host".to_owned()),
    };
    let nullifier = KaigiParticipantNullifier {
        digest: Hash::new(b"nullifier::end"),
        issued_at_ms: 99,
    };
    let end = EndKaigi {
        call_id: call_id.clone(),
        ended_at_ms: Some(1_700_222_000_000),
        commitment: Some(commitment),
        nullifier: Some(nullifier),
        roster_root: Some(Hash::new(b"roster-root")),
        proof: Some(vec![0xDE, 0xAD, 0xBE, 0xEF]),
    };
    let instruction: InstructionBox = Box::new(end).into_instruction_box();

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize Kaigi end instruction");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Kaigi"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize Kaigi end instruction");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn record_kaigi_usage_instruction_json_roundtrip() {
    let call_id = sample_kaigi_id("wonderland", "weekly-sync");
    let usage_commitment = Hash::new(b"usage::commitment");
    let proof = vec![0xAB, 0xCD];
    let usage = RecordKaigiUsage {
        call_id: call_id.clone(),
        duration_ms: 60_000,
        billed_gas: 512,
        usage_commitment: Some(usage_commitment),
        proof: Some(proof),
    };
    let instruction: InstructionBox = Box::new(usage).into_instruction_box();

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize Kaigi usage instruction");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Kaigi"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize Kaigi usage instruction");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn report_kaigi_relay_health_instruction_json_roundtrip() {
    let call_id = sample_kaigi_id("wonderland", "weekly-sync");
    let relay_id = sample_account("wonderland");
    let report = ReportKaigiRelayHealth {
        call_id: call_id.clone(),
        relay_id: relay_id.clone(),
        status: KaigiRelayHealthStatus::Degraded,
        reported_at_ms: 1_701_123_456_789,
        notes: Some("latency spike observed".to_owned()),
    };
    let instruction: InstructionBox = Box::new(report).into_instruction_box();

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize Kaigi relay health instruction");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Kaigi"));

    let reconstructed = value_to_instruction(json_value.clone())
        .expect("deserialize Kaigi relay health instruction");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn set_kaigi_relay_manifest_instruction_json_roundtrip() {
    let call_id = sample_kaigi_id("wonderland", "weekly-sync");
    let relay = sample_account("wonderland");
    let manifest = KaigiRelayManifest {
        hops: vec![KaigiRelayHop {
            relay_id: relay,
            hpke_public_key: vec![0x10, 0x11, 0x12],
            weight: 3,
        }],
        expiry_ms: 1_700_111_000_000,
    };
    let instruction: InstructionBox = Box::new(SetKaigiRelayManifest {
        call_id: call_id.clone(),
        relay_manifest: Some(manifest),
    })
    .into_instruction_box();

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize Kaigi manifest instruction");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Kaigi"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize Kaigi manifest instruction");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn register_kaigi_relay_instruction_json_roundtrip() {
    let relay = sample_account("wonderland");
    let instruction: InstructionBox = Box::new(RegisterKaigiRelay {
        relay: KaigiRelayRegistration {
            relay_id: relay,
            hpke_public_key: vec![0xAA, 0xBB, 0xCC, 0xDD],
            bandwidth_class: 9,
        },
    })
    .into_instruction_box();

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize Kaigi relay instruction");
    let outer = json_value
        .as_object()
        .expect("instruction JSON should be an object");
    assert!(outer.contains_key("Kaigi"));

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize Kaigi relay instruction");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn governance_propose_deploy_contract_instruction_json_roundtrip() {
    let instruction: InstructionBox = Box::new(ProposeDeployContract {
        contract_address: "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
            .parse()
            .expect("contract address"),
        code_hash_hex: "aa".repeat(32),
        abi_hash_hex: "bb".repeat(32),
        abi_version: "1".to_owned(),
        window: Some(AtWindow {
            lower: 10,
            upper: 20,
        }),
        mode: Some(VotingMode::Plain),
        manifest_provenance: None,
    })
    .into_instruction_box();

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize governance instruction");
    assert!(
        json_value
            .as_object()
            .and_then(|map| map.get("ProposeDeployContract"))
            .is_some()
    );

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize governance instruction");
    assert_eq!(reconstructed, instruction);
}

fn validation_fee_account(seed: u8) -> AccountId {
    let keypair = KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("validation-fee fixture keypair");
    AccountId::new(keypair.public_key().clone())
}

fn validation_fee_asset(domain: &str, name: &str) -> AssetDefinitionId {
    AssetDefinitionId::new(
        DomainId::try_new(domain, "universal").expect("validation-fee fixture domain"),
        name.parse().expect("validation-fee fixture asset name"),
    )
}

fn validation_fee_plain_electorate_rules_fixture() -> ValidationFeePlainElectorateRulesV1 {
    ValidationFeePlainElectorateRulesV1 {
        voting_asset_id: "5dHF5UNffENuEg9mhjYwY1jcZ1K5"
            .parse()
            .expect("validation-fee voting asset"),
        bond_escrow_account: validation_fee_account(8),
        slash_receiver_account: validation_fee_account(9),
        ballot_amount: "150".parse().expect("validation-fee ballot amount"),
        ballot_duration_blocks: 3_600,
        citizenship_amount: "10000"
            .parse()
            .expect("validation-fee citizenship amount"),
        max_members: 256,
        conviction_step_blocks: 100,
        max_conviction: 6,
        min_turnout: 1,
        approval_threshold_numerator: 1,
        approval_threshold_denominator: 2,
        eligibility_rule:
            ValidationFeePlainElectorateEligibilityRuleV1::ProposalOperatorAtOrBeforeGateOthersAfterGate,
    }
}

fn validation_fee_payout_binding_fixture() -> ValidationFeeTreasuryPayoutBindingV1 {
    let contract_address: ContractAddress =
        "tairac1qyqqqqqqqqqqqq95fes93ygegsv5enq9mqsz6x4lv4vp9ggff82m7"
            .parse()
            .expect("validation-fee payout contract address");
    ValidationFeeTreasuryPayoutBindingV1 {
        treasury_account_id: contract_address.subject_id(),
        contract_address,
        code_hash: [0x34; 32],
        entrypoint: "autonomous_validation_fee_tick"
            .parse()
            .expect("validation-fee payout entrypoint"),
        sbd_asset_id: validation_fee_asset("cbsi", "sbd"),
        xor_asset_id: validation_fee_asset("xor", "xor"),
        pool_vault_account_id: validation_fee_account(2),
        batch_sbd: validation_fee_payout_batch_sbd(),
        min_xor_out: validation_fee_payout_min_xor(),
        max_xor_out: validation_fee_payout_max_xor(),
        recipients: (3..=6)
            .map(|seed| ValidationFeeTreasuryPayoutRecipientV1 {
                account_id: validation_fee_account(seed),
                share: validation_fee_payout_recipient_share(),
            })
            .collect(),
    }
}

fn validation_fee_policy_fixture(
    payout_binding: Option<ValidationFeeTreasuryPayoutBindingV1>,
) -> ValidationFeePolicyV1 {
    let treasury_account_id = payout_binding.as_ref().map_or_else(
        || validation_fee_account(1),
        |binding| binding.treasury_account_id.clone(),
    );
    ValidationFeePolicyV1 {
        schema_version: VALIDATION_FEE_POLICY_SCHEMA_VERSION,
        chain_id: ChainId::from("validation-fee-js-test"),
        genesis_hash: [0x12; 32],
        policy_version: 1,
        previous_policy_hash: None,
        ds_asset_id: validation_fee_asset("cbsi", "sbd"),
        ds_scale: VALIDATION_FEE_DS_SCALE,
        fee: initial_validation_fee_amount(),
        treasury_account_id,
        charging_mode: ValidationFeeChargingMode::PerQualifyingTransferInstruction,
        effective_from_height: 121_100,
        expires_after_height: None,
        exemption_classes: payout_binding
            .as_ref()
            .map(|_| vec![VALIDATION_FEE_TREASURY_PAYOUT_EXEMPTION_CLASS.to_owned()])
            .unwrap_or_default(),
        treasury_payout_binding: payout_binding,
    }
}

fn assert_validation_fee_policy_instruction_roundtrip(
    policy: ValidationFeePolicyV1,
    payout_lifecycle_proposal_id: Option<[u8; 32]>,
) {
    const WIRE_ID: &str = "iroha_data_model::isi::governance::ProposeValidationFeePolicy";
    let instruction: InstructionBox = ProposeValidationFeePolicy {
        policy,
        payout_lifecycle_proposal_id,
        plain_electorate_rules: validation_fee_plain_electorate_rules_fixture(),
        referendum_window: Some(AtWindow {
            lower: 100,
            upper: 140,
        }),
        mode: Some(VotingMode::Plain),
    }
    .into();
    let original_dyn_bytes = InstructionTrait::dyn_encode(&*instruction);
    assert_eq!(InstructionTrait::id(&*instruction), WIRE_ID);

    let framed =
        iroha_data_model::isi::frame_instruction_payload(WIRE_ID, original_dyn_bytes.as_slice())
            .expect("frame validation-fee instruction");
    let decoded =
        decode_instruction_aligned(&framed).expect("decode framed validation-fee instruction");
    assert_eq!(InstructionTrait::id(&*decoded), WIRE_ID);
    assert_eq!(
        InstructionTrait::dyn_encode(&*decoded),
        original_dyn_bytes,
        "typed frame decode must preserve exact native instruction bytes"
    );

    let json_value =
        instruction_to_json_value(&decoded).expect("render validation-fee instruction JSON");
    let json_payload = json::to_json(&json_value).expect("encode validation-fee JSON");
    let reconstructed =
        value_to_instruction(json_value).expect("rebuild validation-fee instruction");
    assert_eq!(InstructionTrait::id(&*reconstructed), WIRE_ID);
    assert_eq!(
        InstructionTrait::dyn_encode(&*reconstructed),
        original_dyn_bytes,
        "decoded JSON must rebuild the exact native instruction bytes"
    );

    let draft = build_transaction_payload_from_instructions_json(
        ChainId::from("validation-fee-js-test"),
        validation_fee_account(7),
        vec![json_payload],
        authority_fee_payment_json(),
        None,
        Some(1_700_000_000_000),
        Some(60_000),
        Some(9),
    )
    .expect("build validation-fee transaction payload");
    let payload: TransactionPayload =
        json::from_json(&draft.payload_json).expect("decode validation-fee draft payload");
    let Executable::Instructions(batch) = &payload.instructions else {
        panic!("validation-fee draft must contain an instruction batch")
    };
    let rebuilt = batch
        .iter()
        .next()
        .expect("validation-fee draft instruction");
    assert_eq!(InstructionTrait::id(&**rebuilt), WIRE_ID);
    assert_eq!(
        InstructionTrait::dyn_encode(&**rebuilt),
        original_dyn_bytes,
        "buildTransactionPayload path must preserve exact native instruction bytes"
    );
}

#[test]
fn validation_fee_policy_instruction_roundtrips_without_payout() {
    assert_validation_fee_policy_instruction_roundtrip(validation_fee_policy_fixture(None), None);
}

#[test]
fn validation_fee_policy_instruction_roundtrips_with_payout_and_even_hashes() {
    assert_validation_fee_policy_instruction_roundtrip(
        validation_fee_policy_fixture(Some(validation_fee_payout_binding_fixture())),
        Some([0x56; 32]),
    );
}

#[test]
fn validation_fee_policy_instruction_json_rejects_unknown_and_legacy_fields() {
    let instruction: InstructionBox = ProposeValidationFeePolicy {
        policy: validation_fee_policy_fixture(None),
        payout_lifecycle_proposal_id: None,
        plain_electorate_rules: validation_fee_plain_electorate_rules_fixture(),
        referendum_window: Some(AtWindow {
            lower: 100,
            upper: 140,
        }),
        mode: Some(VotingMode::Plain),
    }
    .into();
    let mut value =
        instruction_to_json_value(&instruction).expect("validation-fee instruction JSON");
    value
        .get_mut("ProposeValidationFeePolicy")
        .and_then(json::Value::as_object_mut)
        .expect("validation-fee instruction fields")
        .insert("window".to_owned(), json::Value::Null);
    let error = value_to_instruction(value).expect_err("legacy window alias must be rejected");
    assert!(error.reason.contains("must contain exactly"));

    let mut value =
        instruction_to_json_value(&instruction).expect("validation-fee instruction JSON");
    let policy = value
        .get_mut("ProposeValidationFeePolicy")
        .and_then(|value| value.get_mut("policy"))
        .and_then(json::Value::as_object_mut)
        .expect("validation-fee policy fields");
    policy.remove("chain_id");
    policy.insert(
        "network_id".to_owned(),
        json::Value::String("legacy".to_owned()),
    );
    let error = value_to_instruction(value).expect_err("legacy network_id alias must be rejected");
    assert!(error.reason.contains("must contain exactly"));
}

#[test]
fn validation_fee_policy_proposal_fingerprint_matches_native_kind() {
    for (policy, payout_lifecycle_proposal_id) in [
        (validation_fee_policy_fixture(None), None),
        (
            validation_fee_policy_fixture(Some(validation_fee_payout_binding_fixture())),
            Some([0x56; 32]),
        ),
    ] {
        let plain_electorate_rules = validation_fee_plain_electorate_rules_fixture();
        let expected = ProposalKind::ValidationFeePolicy(ValidationFeePolicyProposal {
            policy: policy.clone(),
            payout_lifecycle_proposal_id,
            plain_electorate_rules: plain_electorate_rules.clone(),
        })
        .fingerprint();
        let policy_json = json::to_json(&policy).expect("validation-fee policy JSON");
        let rules_json =
            json::to_json(&plain_electorate_rules).expect("plain electorate rules JSON");
        let actual = validation_fee_policy_proposal_fingerprint_v1(
            policy_json,
            payout_lifecycle_proposal_id.map(|id| Uint8Array::from(id.to_vec())),
            rules_json,
        )
        .expect("validation-fee policy fingerprint");
        assert_eq!(actual.as_ref(), expected);
    }
}

#[test]
fn validation_fee_payout_lifecycle_proposal_fingerprint_matches_native_kind() {
    let payout_binding = validation_fee_payout_binding_fixture();
    let plain_electorate_rules = validation_fee_plain_electorate_rules_fixture();
    let expected =
        ProposalKind::ValidationFeePayoutLifecycle(ValidationFeePayoutLifecycleProposal {
            payout_binding: payout_binding.clone(),
            plain_electorate_rules: plain_electorate_rules.clone(),
        })
        .fingerprint();
    let actual = validation_fee_payout_lifecycle_proposal_fingerprint_v1(
        json::to_json(&payout_binding).expect("validation-fee payout binding JSON"),
        json::to_json(&plain_electorate_rules).expect("plain electorate rules JSON"),
    )
    .expect("validation-fee payout lifecycle fingerprint");
    assert_eq!(actual.as_ref(), expected);
}

#[test]
fn validation_fee_proposal_fingerprints_match_wallet_release_vectors() {
    let plain_electorate_rules = validation_fee_plain_electorate_rules_fixture();
    let policy = validation_fee_policy_fixture(None);
    let policy_fingerprint = validation_fee_policy_proposal_fingerprint_v1(
        json::to_json(&policy).expect("validation-fee policy JSON"),
        None,
        json::to_json(&plain_electorate_rules).expect("plain electorate rules JSON"),
    )
    .expect("validation-fee policy fingerprint");
    assert_eq!(
        hex::encode(policy_fingerprint.as_ref()),
        "85ecc42a75d3e0da96349b75f0c1ccd1ffb6dff2334486b67edb39f7a86f6a90"
    );

    let payout_binding = validation_fee_payout_binding_fixture();
    let payout_fingerprint = validation_fee_payout_lifecycle_proposal_fingerprint_v1(
        json::to_json(&payout_binding).expect("validation-fee payout binding JSON"),
        json::to_json(&plain_electorate_rules).expect("plain electorate rules JSON"),
    )
    .expect("validation-fee payout lifecycle fingerprint");
    assert_eq!(
        hex::encode(payout_fingerprint.as_ref()),
        "fa1e71c8bec0601d590038626c2a8d3a4b2350f5dd23f76b0a2dfdbbf9e5a84b"
    );
}

#[test]
fn validation_fee_policy_proposal_fingerprint_rejects_unknown_policy_fields() {
    let policy = validation_fee_policy_fixture(None);
    let mut value = json::to_value(&policy).expect("validation-fee policy JSON");
    value
        .as_object_mut()
        .expect("validation-fee policy fields")
        .insert(
            "fee_asset_id".to_owned(),
            json::Value::String("legacy".to_owned()),
        );
    let result = validation_fee_policy_proposal_fingerprint_v1(
        json::to_json(&value).expect("legacy validation-fee policy JSON"),
        None,
        json::to_json(&validation_fee_plain_electorate_rules_fixture())
            .expect("plain electorate rules JSON"),
    );
    let error = match result {
        Ok(_) => panic!("legacy policy alias must be rejected"),
        Err(error) => error,
    };
    assert!(error.reason.contains("must contain exactly"));
}

#[test]
fn validation_fee_policy_proposal_fingerprint_rejects_wrong_contract_subject() {
    let mut policy = validation_fee_policy_fixture(Some(validation_fee_payout_binding_fixture()));
    policy.treasury_account_id = validation_fee_account(9);
    let result = validation_fee_policy_proposal_fingerprint_v1(
        json::to_json(&policy).expect("mismatched validation-fee policy JSON"),
        Some(Uint8Array::from(vec![0x56; 32])),
        json::to_json(&validation_fee_plain_electorate_rules_fixture())
            .expect("plain electorate rules JSON"),
    );
    let error = match result {
        Ok(_) => panic!("mismatched payout contract subject must be rejected"),
        Err(error) => error,
    };
    assert!(
        error
            .reason
            .contains("contract subject must equal the policy treasury")
    );
}

#[test]
fn validation_fee_proposal_fingerprints_reject_non_exact_plain_rules() {
    let rules = validation_fee_plain_electorate_rules_fixture();
    let mut value = json::to_value(&rules).expect("plain electorate rules JSON");
    value
        .as_object_mut()
        .expect("plain electorate rules fields")
        .insert(
            "voting_mode".to_owned(),
            json::Value::String("Plain".to_owned()),
        );
    let result = validation_fee_policy_proposal_fingerprint_v1(
        json::to_json(&validation_fee_policy_fixture(None)).expect("validation-fee policy JSON"),
        None,
        json::to_json(&value).expect("legacy plain electorate rules JSON"),
    );
    let error = match result {
        Ok(_) => panic!("unknown plain electorate rule fields must fail closed"),
        Err(error) => error,
    };
    assert!(error.reason.contains("must contain exactly"));
}

#[test]
fn validation_fee_payout_lifecycle_fingerprint_rejects_invalid_binding() {
    let mut payout_binding = validation_fee_payout_binding_fixture();
    payout_binding.code_hash = [0; 32];
    let result = validation_fee_payout_lifecycle_proposal_fingerprint_v1(
        json::to_json(&payout_binding).expect("validation-fee payout binding JSON"),
        json::to_json(&validation_fee_plain_electorate_rules_fixture())
            .expect("plain electorate rules JSON"),
    );
    let error = match result {
        Ok(_) => panic!("invalid payout binding must fail closed"),
        Err(error) => error,
    };
    assert!(error.reason.contains("code hash must be non-zero"));
}

#[test]
fn retired_sccp_route_manifest_instructions_are_rejected() {
    for retired in ["UpsertSccpRouteManifest", "RemoveSccpRouteManifest"] {
        let value = json::Value::Object(json::Map::from_iter([(
            retired.to_owned(),
            json::Value::Object(json::Map::new()),
        )]));
        let error = value_to_instruction(value)
            .expect_err("retired SCCP route-manifest instruction must not decode");
        assert!(
            error.reason.contains("unsupported instruction"),
            "unexpected rejection for {retired}: {}",
            error.reason
        );
    }
}

#[test]
fn retired_sns_mutation_instructions_are_rejected() {
    for retired in [
        "RegisterSnsName",
        "RenewSnsName",
        "TransferSnsName",
        "UpdateSnsNameControllers",
        "FreezeSnsName",
        "UnfreezeSnsName",
    ] {
        let value = json::Value::Object(json::Map::from_iter([(
            retired.to_owned(),
            json::Value::Object(json::Map::new()),
        )]));
        let error = value_to_instruction(value)
            .expect_err("retired SNS mutation instruction must not decode");
        assert!(
            error.reason.contains("unsupported instruction"),
            "unexpected rejection for {retired}: {}",
            error.reason
        );
    }
}

#[test]
fn governance_cast_zk_ballot_instruction_json_roundtrip() {
    let instruction: InstructionBox = Box::new(CastZkBallot {
        election_id: "ref-1".to_owned(),
        proof_b64: STANDARD.encode([0x01, 0x02, 0x03]),
        public_inputs_json: r#"{"tally":"aye"}"#.to_owned(),
    })
    .into_instruction_box();

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize CastZkBallot instruction");
    assert!(
        json_value
            .as_object()
            .and_then(|map| map.get("CastZkBallot"))
            .is_some()
    );

    let reconstructed = value_to_instruction(json_value).expect("deserialize CastZkBallot");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn governance_cast_zk_ballot_public_inputs_rejects_deprecated_keys() {
    let mut inner = json::Map::new();
    let owner = canonical_owner_literal("wonderland");
    inner.insert(
        "election_id".to_owned(),
        json::Value::String("ref-1".to_owned()),
    );
    inner.insert(
        "proof_b64".to_owned(),
        json::Value::String(BASE64.encode([0x01, 0x02])),
    );
    inner.insert(
        "public_inputs_json".to_owned(),
        json::Value::String(format!(
            r#"{{"owner":"{owner}","amount":"10","durationBlocks":64}}"#
        )),
    );
    let mut outer = json::Map::new();
    outer.insert("CastZkBallot".to_owned(), json::Value::Object(inner));

    assert!(value_to_instruction(json::Value::Object(outer)).is_err());
}

#[test]
fn governance_cast_zk_ballot_public_inputs_canonicalizes_hex_hints() {
    let mut inner = json::Map::new();
    let owner = canonical_owner_literal("wonderland");
    inner.insert(
        "election_id".to_owned(),
        json::Value::String("ref-1".to_owned()),
    );
    inner.insert(
        "proof_b64".to_owned(),
        json::Value::String(BASE64.encode([0x01, 0x02])),
    );
    inner.insert(
        "public_inputs_json".to_owned(),
        json::Value::String(
            format!(
                r#"{{"owner":"{owner}","amount":"10","duration_blocks":64,"root_hint":"0x{}","nullifier":"blake2b32:{}"}}"#,
                "Aa".repeat(32),
                "BB".repeat(32)
            ),
        ),
    );
    let mut outer = json::Map::new();
    outer.insert("CastZkBallot".to_owned(), json::Value::Object(inner));

    let instruction =
        value_to_instruction(json::Value::Object(outer)).expect("deserialize CastZkBallot");
    let ballot = instruction
        .as_any()
        .downcast_ref::<CastZkBallot>()
        .expect("CastZkBallot");
    let parsed: json::Value =
        json::from_str(&ballot.public_inputs_json).expect("parse public inputs");
    let root_hint = parsed
        .get("root_hint")
        .and_then(json::Value::as_str)
        .expect("root_hint");
    let nullifier = parsed
        .get("nullifier")
        .and_then(json::Value::as_str)
        .expect("nullifier");
    assert_eq!(root_hint, "aa".repeat(32));
    assert_eq!(nullifier, "bb".repeat(32));
}

#[test]
fn governance_cast_zk_ballot_public_inputs_rejects_noncanonical_owner() {
    let mut inner = json::Map::new();
    let owner = noncanonical_owner_literal("wonderland");
    inner.insert(
        "election_id".to_owned(),
        json::Value::String("ref-1".to_owned()),
    );
    inner.insert(
        "proof_b64".to_owned(),
        json::Value::String(BASE64.encode([0x01])),
    );
    inner.insert(
        "public_inputs_json".to_owned(),
        json::Value::String(format!(
            r#"{{"owner":"{owner}","amount":"10","duration_blocks":64}}"#
        )),
    );
    let mut outer = json::Map::new();
    outer.insert("CastZkBallot".to_owned(), json::Value::Object(inner));

    assert!(value_to_instruction(json::Value::Object(outer)).is_err());
}

#[test]
fn governance_cast_zk_ballot_public_inputs_accepts_fractional_and_wide_quantity_hints() {
    let owner = canonical_owner_literal("wonderland");
    let wide = "340282366920938463463374607431768211456.25";
    for amount in ["1.25", wide] {
        let mut value = norito_json!({
            "owner": owner,
            "amount": amount,
            "duration_blocks": 64,
        });
        normalize_zk_ballot_public_inputs(&mut value, "CastZkBallot.public_inputs_json")
            .expect("canonical Quantity lock hint must normalize");
        assert_eq!(
            value.get("amount").and_then(json::Value::as_str),
            Some(amount)
        );
    }
}

#[test]
fn governance_cast_zk_ballot_public_inputs_rejects_invalid_quantity_hints() {
    let owner = canonical_owner_literal("wonderland");
    let oversized = format!("1{}", "0".repeat(200));
    let invalid = [
        ("negative", json::Value::String("-1".to_owned())),
        ("leading zero", json::Value::String("01".to_owned())),
        (
            "trailing fractional zero",
            json::Value::String("1.0".to_owned()),
        ),
        ("explicit plus", json::Value::String("+1".to_owned())),
        ("leading whitespace", json::Value::String(" 1".to_owned())),
        ("trailing whitespace", json::Value::String("1 ".to_owned())),
        ("exponent", json::Value::String("1e3".to_owned())),
        ("overflow", json::Value::String(oversized)),
        (
            "number",
            json::from_str::<json::Value>("1").expect("JSON number"),
        ),
        ("boolean", json::Value::Bool(true)),
        ("array", json::Value::Array(Vec::new())),
        ("object", json::Value::Object(json::Map::new())),
    ];
    for (case, amount) in invalid {
        let mut map = json::Map::new();
        map.insert("owner".to_owned(), json::Value::String(owner.clone()));
        map.insert("amount".to_owned(), amount);
        map.insert(
            "duration_blocks".to_owned(),
            json::from_str::<json::Value>("64").expect("JSON number"),
        );
        let mut value = json::Value::Object(map);
        let error =
            normalize_zk_ballot_public_inputs(&mut value, "CastZkBallot.public_inputs_json")
                .expect_err("invalid Quantity lock hint must be rejected");
        assert!(
            error.reason.contains(".amount"),
            "unexpected {case} rejection: {}",
            error.reason
        );
    }
}

#[test]
fn governance_cast_zk_ballot_public_inputs_rejects_partial_hints() {
    let mut inner = json::Map::new();
    let owner = canonical_owner_literal("wonderland");
    inner.insert(
        "election_id".to_owned(),
        json::Value::String("ref-1".to_owned()),
    );
    inner.insert(
        "proof_b64".to_owned(),
        json::Value::String(BASE64.encode([0x01])),
    );
    inner.insert(
        "public_inputs_json".to_owned(),
        json::Value::String(format!(r#"{{"owner":"{owner}"}}"#)),
    );
    let mut outer = json::Map::new();
    outer.insert("CastZkBallot".to_owned(), json::Value::Object(inner));

    assert!(value_to_instruction(json::Value::Object(outer)).is_err());
}

#[test]
fn governance_cast_zk_ballot_public_inputs_rejects_deprecated_aliases() {
    let mut inner = json::Map::new();
    let owner = canonical_owner_literal("wonderland");
    inner.insert(
        "election_id".to_owned(),
        json::Value::String("ref-1".to_owned()),
    );
    inner.insert(
        "proof_b64".to_owned(),
        json::Value::String(BASE64.encode([0x01])),
    );
    inner.insert(
        "public_inputs_json".to_owned(),
        json::Value::String(format!(
            r#"{{"owner":"{owner}","amount":"10","duration_blocks":64,"rootHint":"aa"}}"#
        )),
    );
    let mut outer = json::Map::new();
    outer.insert("CastZkBallot".to_owned(), json::Value::Object(inner));

    assert!(value_to_instruction(json::Value::Object(outer)).is_err());
}

#[test]
fn governance_cast_zk_ballot_public_inputs_rejects_invalid_hex() {
    let mut inner = json::Map::new();
    let owner = canonical_owner_literal("wonderland");
    inner.insert(
        "election_id".to_owned(),
        json::Value::String("ref-1".to_owned()),
    );
    inner.insert(
        "proof_b64".to_owned(),
        json::Value::String(BASE64.encode([0x01])),
    );
    inner.insert(
        "public_inputs_json".to_owned(),
        json::Value::String(format!(
            r#"{{"owner":"{owner}","amount":"10","duration_blocks":64,"root_hint":"not-hex"}}"#
        )),
    );
    let mut outer = json::Map::new();
    outer.insert("CastZkBallot".to_owned(), json::Value::Object(inner));

    assert!(value_to_instruction(json::Value::Object(outer)).is_err());
}

#[test]
fn governance_cast_zk_ballot_public_inputs_rejects_non_object_json() {
    let mut inner = json::Map::new();
    inner.insert(
        "election_id".to_owned(),
        json::Value::String("ref-1".to_owned()),
    );
    inner.insert(
        "proof_b64".to_owned(),
        json::Value::String(BASE64.encode([0x01])),
    );
    inner.insert(
        "public_inputs_json".to_owned(),
        json::Value::String("[1,2]".to_owned()),
    );
    let mut outer = json::Map::new();
    outer.insert("CastZkBallot".to_owned(), json::Value::Object(inner));

    assert!(value_to_instruction(json::Value::Object(outer)).is_err());
}

#[test]
fn governance_cast_plain_ballot_instruction_json_roundtrip() {
    let owner = sample_account("wonderland");
    let instruction: InstructionBox = Box::new(CastPlainBallot {
        referendum_id: "ref-plain".to_owned(),
        owner: owner.clone(),
        amount: 1_000_u64.into(),
        duration_blocks: 42,
        direction: 1,
    })
    .into_instruction_box();

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize CastPlainBallot instruction");
    assert!(
        json_value
            .as_object()
            .and_then(|map| map.get("CastPlainBallot"))
            .is_some()
    );

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize CastPlainBallot");
    assert_eq!(reconstructed, instruction);

    // Ensure owner round-tripped correctly.
    let owner_json = json_value
        .as_object()
        .unwrap()
        .get("CastPlainBallot")
        .and_then(|value| value.get("owner"))
        .and_then(|value| value.as_str())
        .expect("owner string present");
    assert_eq!(owner_json, account_json_literal(&owner));
}

#[test]
fn governance_cast_plain_ballot_accepts_fractional_and_wide_quantities() {
    let owner = sample_account("wonderland");
    let wide = "340282366920938463463374607431768211456.25";
    for amount in ["1.25", wide] {
        let instruction = value_to_instruction(cast_plain_ballot_json(
            &owner,
            json::Value::String(amount.to_owned()),
        ))
        .expect("canonical plain-ballot Quantity must deserialize");
        let ballot = instruction
            .as_any()
            .downcast_ref::<CastPlainBallot>()
            .expect("CastPlainBallot");
        assert_eq!(ballot.amount.to_string(), amount);

        let encoded = instruction_to_json_value(&instruction).expect("serialize CastPlainBallot");
        assert_eq!(
            encoded
                .get("CastPlainBallot")
                .and_then(|value| value.get("amount"))
                .and_then(json::Value::as_str),
            Some(amount)
        );
    }
}

#[test]
fn governance_cast_plain_ballot_rejects_invalid_quantity_shapes_and_text() {
    let owner = sample_account("wonderland");
    let invalid = [
        ("negative", json::Value::String("-1".to_owned())),
        ("leading zero", json::Value::String("01".to_owned())),
        (
            "trailing fractional zero",
            json::Value::String("1.0".to_owned()),
        ),
        ("explicit plus", json::Value::String("+1".to_owned())),
        ("whitespace", json::Value::String(" 1".to_owned())),
        (
            "number",
            json::from_str::<json::Value>("1").expect("JSON number"),
        ),
        ("null", json::Value::Null),
        ("boolean", json::Value::Bool(true)),
        ("array", json::Value::Array(Vec::new())),
        ("object", json::Value::Object(json::Map::new())),
    ];
    for (case, amount) in invalid {
        let error = value_to_instruction(cast_plain_ballot_json(&owner, amount))
            .expect_err("invalid plain-ballot Quantity must be rejected");
        assert!(
            error.reason.contains("CastPlainBallot.amount"),
            "unexpected {case} rejection: {}",
            error.reason
        );
    }
}

#[test]
fn governance_register_citizen_instruction_json_roundtrip() {
    let owner = sample_account("wonderland");
    let instruction: InstructionBox = Box::new(RegisterCitizen {
        owner: owner.clone(),
        amount: "10000.25".parse().expect("canonical Quantity"),
    })
    .into_instruction_box();

    let json_value =
        instruction_to_json_value(&instruction).expect("serialize RegisterCitizen instruction");
    assert!(
        json_value
            .as_object()
            .and_then(|map| map.get("RegisterCitizen"))
            .is_some()
    );

    let reconstructed =
        value_to_instruction(json_value.clone()).expect("deserialize RegisterCitizen");
    assert_eq!(reconstructed, instruction);

    let owner_json = json_value
        .as_object()
        .unwrap()
        .get("RegisterCitizen")
        .and_then(|value| value.get("owner"))
        .and_then(|value| value.as_str())
        .expect("owner string present");
    assert_eq!(owner_json, account_json_literal(&owner));
}

#[test]
fn governance_register_citizen_accepts_fractional_and_wide_quantities() {
    let owner = sample_account("wonderland");
    let wide = "340282366920938463463374607431768211456.25";
    for amount in ["1.25", wide] {
        let instruction = value_to_instruction(register_citizen_json(
            &owner,
            json::Value::String(amount.to_owned()),
        ))
        .expect("canonical citizen-bond Quantity must deserialize");
        let register = instruction
            .as_any()
            .downcast_ref::<RegisterCitizen>()
            .expect("RegisterCitizen");
        assert_eq!(register.amount.to_string(), amount);
    }
}

#[test]
fn governance_register_citizen_rejects_invalid_quantity_shapes_and_text() {
    let owner = sample_account("wonderland");
    let invalid = [
        ("negative", json::Value::String("-1".to_owned())),
        ("leading zero", json::Value::String("01".to_owned())),
        (
            "trailing fractional zero",
            json::Value::String("1.0".to_owned()),
        ),
        ("explicit plus", json::Value::String("+1".to_owned())),
        ("leading whitespace", json::Value::String(" 1".to_owned())),
        ("trailing whitespace", json::Value::String("1 ".to_owned())),
        ("exponent", json::Value::String("1e3".to_owned())),
        (
            "number",
            json::from_str::<json::Value>("1").expect("JSON number"),
        ),
        ("null", json::Value::Null),
        ("boolean", json::Value::Bool(true)),
        ("array", json::Value::Array(Vec::new())),
        ("object", json::Value::Object(json::Map::new())),
    ];
    for (case, amount) in invalid {
        let error = value_to_instruction(register_citizen_json(&owner, amount))
            .expect_err("invalid citizen-bond Quantity must be rejected");
        assert!(
            error.reason.contains("RegisterCitizen.amount"),
            "unexpected {case} rejection: {}",
            error.reason
        );
    }
}

#[test]
fn governance_enact_referendum_instruction_json_roundtrip() {
    let instruction: InstructionBox = Box::new(EnactReferendum {
        referendum_id: sample_hash(0x11),
        preimage_hash: sample_hash(0x22),
        at_window: AtWindow {
            lower: 0,
            upper: 100,
        },
    })
    .into_instruction_box();

    let json_value = instruction_to_json_value(&instruction).expect("serialize EnactReferendum");
    assert!(
        json_value
            .as_object()
            .and_then(|map| map.get("EnactReferendum"))
            .is_some()
    );

    let reconstructed = value_to_instruction(json_value).expect("deserialize EnactReferendum");
    assert_eq!(reconstructed, instruction);
}

#[test]
fn governance_finalize_referendum_instruction_json_roundtrip() {
    let instruction: InstructionBox = Box::new(FinalizeReferendum {
        referendum_id: "ref-final".to_owned(),
        proposal_id: sample_hash(0x33),
    })
    .into_instruction_box();

    let json_value = instruction_to_json_value(&instruction).expect("serialize FinalizeReferendum");
    assert!(
        json_value
            .as_object()
            .and_then(|map| map.get("FinalizeReferendum"))
            .is_some()
    );

    let reconstructed = value_to_instruction(json_value).expect("deserialize FinalizeReferendum");
    assert_eq!(reconstructed, instruction);
}
