use iroha_data_model::soracloud::SoraDecryptionRequestRecordV1;

#[test]
fn authoritative_service_public_discovery_reads_world_state() -> Result<(), eyre::Report> {
    use iroha_core::state::World;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        let mut world = World::default();
        let bundle = fixture_bundle("1.0.0");
        let service_name = bundle.service.service_name.clone();
        let discovery = SoracloudPublicServiceDiscoveryV1 {
            schema_version: PUBLIC_SERVICE_DISCOVERY_SCHEMA_VERSION_V1,
            service_name: service_name.to_string(),
            service_version: bundle.service.service_version.clone(),
            execution_plane: format!("{:?}", bundle.service.execution_plane),
            runtime: format!("{:?}", bundle.container.runtime),
            route_host: bundle
                .service
                .route
                .as_ref()
                .expect("fixture route")
                .host
                .clone(),
            path_prefix: bundle
                .service
                .route
                .as_ref()
                .expect("fixture route")
                .path_prefix
                .clone(),
            base_url: "https://web_portal.taira.sora.org/api/v1/".to_owned(),
            healthcheck_path: bundle.container.lifecycle.healthcheck_path.clone(),
            healthcheck_url: Some("https://web_portal.taira.sora.org/api/v1/health".to_owned()),
            service_manifest_hash: bundle.service_manifest_hash(),
            container_manifest_hash: bundle.container_manifest_hash(),
            deployment_bundle_hash: Hash::new(Encode::encode(&bundle)),
            content_cid: "bafytestpublicdiscovery".to_owned(),
            public_discovery_url:
                "https://taira.sora.org/sorafs/cid/bafytestpublicdiscovery/index.json".to_owned(),
            public_discovery_cid_host_url:
                "https://bafytestpublicdiscovery.sorafs.taira.sora.org/index.json".to_owned(),
            manifest_digest_hex: "deadbeef".to_owned(),
            manifest_id_hex: Some("feedface".to_owned()),
        };
        let registry = SoracloudPublicServiceDiscoveryRegistryV1 {
            schema_version: PUBLIC_SERVICE_DISCOVERY_SCHEMA_VERSION_V1,
            service_name: service_name.to_string(),
            current_version: bundle.service.service_version.clone(),
            revisions: BTreeMap::from([(
                bundle.service.service_version.clone(),
                discovery.clone(),
            )]),
        };

        let mut deployment = service_deployment_fixture(&bundle, None);
        deployment.config_generation = 1;
        deployment.service_configs.insert(
            PUBLIC_SERVICE_DISCOVERY_CONFIG_NAME.to_string(),
            SoraServiceConfigEntryV1 {
                schema_version: iroha_data_model::soracloud::SORA_SERVICE_CONFIG_ENTRY_VERSION_V1,
                config_name: PUBLIC_SERVICE_DISCOVERY_CONFIG_NAME.to_string(),
                value_hash: Hash::new(
                    norito::json::to_vec(&registry).expect("registry json should encode"),
                ),
                value_json: Json::from(
                    norito::json::to_json(&registry)
                        .expect("registry json should encode")
                        .as_str(),
                ),
                last_update_sequence: 21,
            },
        );
        insert_service_fixture(&mut world, &bundle, deployment);

        let app = mk_app_state_for_tests_with_world(world);
        let response =
            authoritative_service_public_discovery_response(&app, service_name.as_ref(), None)
                .map_err(|err| {
                    eyre::eyre!("authoritative service public discovery query failed: {err:?}")
                })?;
        assert_eq!(response.discovery.content_cid, "bafytestpublicdiscovery");
        assert_eq!(
            response.discovery.public_discovery_cid_host_url,
            "https://bafytestpublicdiscovery.sorafs.taira.sora.org/index.json"
        );

        let snapshot = control_plane_snapshot(&app, Some(service_name.as_ref()), 10)?;
        assert_eq!(snapshot.services.len(), 1);
        assert_eq!(
            snapshot.services[0].public_discovery_content_cid.as_deref(),
            Some("bafytestpublicdiscovery")
        );
        assert_eq!(
            snapshot.services[0]
                .latest_revision
                .as_ref()
                .and_then(|revision| revision.public_discovery_url.as_deref()),
            Some("https://taira.sora.org/sorafs/cid/bafytestpublicdiscovery/index.json")
        );
        Ok(())
    })
}

#[test]
fn authoritative_service_secret_status_reads_world_state() -> Result<(), eyre::Report> {
    use iroha_core::state::World;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        let mut world = World::default();
        let bundle = fixture_bundle("1.0.0");
        let secret = SecretEnvelopeV1 {
            schema_version: iroha_data_model::soracloud::SECRET_ENVELOPE_VERSION_V1,
            encryption: SecretEnvelopeEncryptionV1::ClientCiphertext,
            key_id: "kms/config/test".to_string(),
            key_version: std::num::NonZeroU32::new(7).expect("non-zero"),
            nonce: vec![1, 2, 3, 4],
            ciphertext: b"encrypted-db-password".to_vec(),
            commitment: Hash::new(b"service-secret"),
            aad_digest: None,
        };
        let mut deployment = service_deployment_fixture(&bundle, None);
        deployment.secret_generation = 3;
        deployment.service_secrets.insert(
            "db/password".to_string(),
            SoraServiceSecretEntryV1 {
                schema_version: iroha_data_model::soracloud::SORA_SERVICE_SECRET_ENTRY_VERSION_V1,
                secret_name: "db/password".to_string(),
                envelope: secret.clone(),
                last_update_sequence: 9,
            },
        );
        insert_service_fixture(&mut world, &bundle, deployment);

        let app = mk_app_state_for_tests_with_world(world);
        let response =
            authoritative_service_secret_status_response(&app, "web_portal", Some("db/password"))
                .map_err(|err| {
                eyre::eyre!("authoritative service secret status query failed: {err:?}")
            })?;
        assert_eq!(response.service_name, "web_portal");
        assert_eq!(response.current_version, "1.0.0");
        assert_eq!(response.secret_generation, 3);
        assert_eq!(response.secret_entry_count, 1);
        assert_eq!(response.secrets[0].secret_name, "db/password");
        assert_eq!(
            response.secrets[0].encryption,
            SecretEnvelopeEncryptionV1::ClientCiphertext
        );
        assert_eq!(response.secrets[0].key_id, "kms/config/test");
        assert_eq!(response.secrets[0].key_version, 7);
        assert_eq!(response.secrets[0].commitment, Hash::new(b"service-secret"));
        assert_eq!(
            response.secrets[0].ciphertext_bytes,
            u64::try_from(secret.ciphertext.len()).expect("fits in u64")
        );
        assert_eq!(response.secrets[0].last_update_sequence, 9);
        Ok(())
    })
}

#[test]
fn authoritative_model_weight_status_reads_world_state() -> Result<(), eyre::Report> {
    use iroha_core::state::World;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        let mut world = World::default();
        let bundle = fixture_bundle_with_training("1.0.0", true);
        let service_name = bundle.service.service_name.clone();
        insert_default_service_fixture(&mut world, &bundle);
        world.soracloud_model_registries_mut_for_testing().insert(
            (service_name.as_ref().to_owned(), "vision_model".to_string()),
            iroha_data_model::soracloud::SoraModelRegistryV1 {
                schema_version: iroha_data_model::soracloud::SORA_MODEL_REGISTRY_VERSION_V1,
                service_name: service_name.clone(),
                service_version: bundle.service.service_version.clone(),
                model_name: "vision_model".to_string(),
                current_version: Some("v2".to_string()),
                updated_sequence: 9,
            },
        );
        world
            .soracloud_model_weight_versions_mut_for_testing()
            .insert(
                (
                    service_name.as_ref().to_owned(),
                    "vision_model".to_string(),
                    "v2".to_string(),
                ),
                iroha_data_model::soracloud::SoraModelWeightVersionRecordV1 {
                    schema_version:
                        iroha_data_model::soracloud::SORA_MODEL_WEIGHT_VERSION_RECORD_VERSION_V1,
                    service_name: service_name.clone(),
                    service_version: bundle.service.service_version.clone(),
                    model_name: "vision_model".to_string(),
                    weight_version: "v2".to_string(),
                    parent_version: Some("v1".to_string()),
                    training_job_id: "job-1".to_string(),
                    source_provenance: Some(
                        iroha_data_model::soracloud::SoraModelProvenanceRefV1 {
                            kind:
                                iroha_data_model::soracloud::SoraModelProvenanceKindV1::TrainingJob,
                            id: "job-1".to_string(),
                        },
                    ),
                    weight_artifact_hash: Hash::new(b"weights"),
                    dataset_ref: "dataset://train".to_string(),
                    training_config_hash: Hash::new(b"train-config"),
                    reproducibility_hash: Hash::new(b"repro"),
                    provenance_attestation_hash: Hash::new(b"prov"),
                    registered_sequence: 7,
                    promoted_sequence: Some(9),
                    gate_report_hash: Some(Hash::new(b"gate")),
                    promoted_by: Some(checked_test_keypair(0x74).public_key().clone()),
                },
            );

        let app = mk_app_state_for_tests_with_world(world);
        let response =
            authoritative_model_weight_status_response(&app, "web_portal", "vision_model")
                .map_err(|err| {
                    eyre::eyre!("authoritative model weight status query failed: {err:?}")
                })?;
        assert_eq!(response.model.current_version.as_deref(), Some("v2"));
        assert_eq!(response.model.version_count, 1);
        assert_eq!(response.model.versions[0].training_job_id, "job-1");
        Ok(())
    })
}

#[test]
fn authoritative_model_artifact_status_reads_world_state() -> Result<(), eyre::Report> {
    use iroha_core::state::World;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        let mut world = World::default();
        let bundle = fixture_bundle_with_training("1.0.0", true);
        let service_name = bundle.service.service_name.clone();
        insert_default_service_fixture(&mut world, &bundle);
        world.soracloud_model_artifacts_mut_for_testing().insert(
            (service_name.as_ref().to_owned(), "job-1".to_string()),
            iroha_data_model::soracloud::SoraModelArtifactRecordV1 {
                schema_version: iroha_data_model::soracloud::SORA_MODEL_ARTIFACT_RECORD_VERSION_V1,
                service_name: service_name.clone(),
                service_version: bundle.service.service_version.clone(),
                model_name: "vision_model".to_string(),
                artifact_id: "job-1".to_string(),
                training_job_id: "job-1".to_string(),
                weight_version: Some("v2".to_string()),
                source_provenance: Some(iroha_data_model::soracloud::SoraModelProvenanceRefV1 {
                    kind: iroha_data_model::soracloud::SoraModelProvenanceKindV1::TrainingJob,
                    id: "job-1".to_string(),
                }),
                weight_artifact_hash: Hash::new(b"weights"),
                dataset_ref: "dataset://train".to_string(),
                training_config_hash: Hash::new(b"train-config"),
                reproducibility_hash: Hash::new(b"repro"),
                provenance_attestation_hash: Hash::new(b"prov"),
                registered_sequence: 8,
                consumed_by_version: Some("v2".to_string()),
                chunk_manifest_root: None,
            },
        );

        let app = mk_app_state_for_tests_with_world(world);
        let response = authoritative_model_artifact_status_response(
            &app,
            "web_portal",
            Some("vision_model"),
            Some("job-1"),
            Some("job-1"),
            Some("v2"),
        )
        .map_err(|err| eyre::eyre!("authoritative model artifact status query failed: {err:?}"))?;
        assert_eq!(response.artifact.training_job_id, "job-1");
        assert_eq!(response.artifact.artifact_id, "job-1");
        assert_eq!(response.artifact.consumed_by_version.as_deref(), Some("v2"));
        Ok(())
    })
}

#[test]
fn authoritative_uploaded_model_status_reads_world_state() -> Result<(), eyre::Report> {
    use iroha_core::state::World;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move {
        let mut world = World::default();
        let service_name: Name = "web_portal".parse().expect("service name");
        let bundle_root = Hash::new(b"bundle-root");
        let chunk_manifest_root = Hash::new(b"chunk-manifest-root");

        world
            .soracloud_uploaded_model_bundles_mut_for_testing()
            .insert(
                (
                    service_name.as_ref().to_owned(),
                    "upload-1".to_string(),
                    "v1".to_string(),
                ),
                SoraUploadedModelBundleV1 {
                    schema_version:
                        iroha_data_model::soracloud::SORA_UPLOADED_MODEL_BUNDLE_VERSION_V1,
                    service_name: service_name.clone(),
                    model_id: "upload-1".to_string(),
                    weight_version: "v1".to_string(),
                    family: "decoder-only".to_string(),
                    modalities: vec!["text".to_string(), "image".to_string()],
                    plaintext_root: Hash::new(b"plaintext-root"),
                    runtime_format: SoraUploadedModelRuntimeFormatV1::HuggingFaceSafetensors,
                    bundle_root,
                    sorafs_manifest_digest:
                        iroha_data_model::sorafs::pin_registry::ManifestDigest::new(
                            [0xA5; 32],
                        ),
                    chunk_count: 1,
                    plaintext_bytes: 16,
                    ciphertext_bytes: 24,
                    chunk_manifest_root,
                    upload_recipient:
                        iroha_data_model::soracloud::SoraUploadedModelEncryptionRecipientV1 {
                            schema_version: iroha_data_model::soracloud::SORA_UPLOADED_MODEL_ENCRYPTION_RECIPIENT_VERSION_V1,
                            key_id: "soracloud-upload".to_string(),
                            key_version: std::num::NonZeroU32::new(1).expect("non-zero key version"),
                            kem: iroha_data_model::soracloud::SoraUploadedModelKeyEncapsulationV1::X25519HkdfSha256,
                            aead: iroha_data_model::soracloud::SoraUploadedModelKeyWrapAeadV1::Aes256Gcm,
                            public_key_bytes: vec![7u8; 32],
                            public_key_fingerprint: Hash::new([7u8; 32]),
                        },
                    wrapped_bundle_key:
                        iroha_data_model::soracloud::SoraUploadedModelWrappedKeyV1 {
                            schema_version: iroha_data_model::soracloud::SORA_UPLOADED_MODEL_WRAPPED_KEY_VERSION_V1,
                            recipient_key_id: "soracloud-upload".to_string(),
                            recipient_key_version: std::num::NonZeroU32::new(1).expect("non-zero key version"),
                            kem: iroha_data_model::soracloud::SoraUploadedModelKeyEncapsulationV1::X25519HkdfSha256,
                            aead: iroha_data_model::soracloud::SoraUploadedModelKeyWrapAeadV1::Aes256Gcm,
                            ephemeral_public_key: vec![8u8; 32],
                            nonce: vec![9u8; 12],
                            wrapped_key_ciphertext: vec![10u8; 48],
                            ciphertext_hash: Hash::new([10u8; 48]),
                            aad_digest: Hash::new(b"wrapped-aad"),
                        },
                    pricing_policy: SoraUploadedModelPricingPolicyV1 {
                        storage_price: "0.000000001"
                            .parse()
                            .expect("canonical storage price"),
                    },
                    decryption_policy_ref: "policy-1".to_string(),
                },
            );
        world.soracloud_model_artifacts_mut_for_testing().insert(
            (service_name.as_ref().to_owned(), "artifact-1".to_string()),
            iroha_data_model::soracloud::SoraModelArtifactRecordV1 {
                schema_version:
                    iroha_data_model::soracloud::SORA_MODEL_ARTIFACT_RECORD_VERSION_V1,
                service_name: service_name.clone(),
                service_version: "1.0.0".to_string(),
                model_name: "vision_model".to_string(),
                artifact_id: "artifact-1".to_string(),
                training_job_id: "artifact-1".to_string(),
                weight_version: Some("v1".to_string()),
                source_provenance: Some(SoraModelProvenanceRefV1 {
                    kind: SoraModelProvenanceKindV1::UserUpload,
                    id: "upload-1".to_string(),
                }),
                weight_artifact_hash: Hash::new(b"weights"),
                dataset_ref: "hf://repo".to_string(),
                training_config_hash: Hash::new(b"cfg"),
                reproducibility_hash: Hash::new(b"repro"),
                provenance_attestation_hash: Hash::new(b"prov"),
                registered_sequence: 11,
                consumed_by_version: Some("v1".to_string()),
                chunk_manifest_root: Some(chunk_manifest_root),
            },
        );

        let app = mk_app_state_for_tests_with_world(world);
        let response =
            authoritative_uploaded_model_status_response(&app, "web_portal", "upload-1", "v1")
                .map_err(|err| eyre::eyre!("uploaded model status query failed: {err:?}"))?;
        assert_eq!(response.bundle.sorafs_manifest_digest.as_bytes(), &[0xA5; 32]);
        assert_eq!(
            response
                .artifact
                .as_ref()
                .map(|artifact| artifact.artifact_id.as_str()),
            Some("artifact-1")
        );
        let err = authoritative_uploaded_model_status_from_query(
            &app,
            &UploadedModelStatusQuery {
                service_name: "web_portal".to_string(),
                weight_version: "v1".to_string(),
                model_id: Some("upload-1".to_string()),
                model_name: None,
                bundle_root: Some(Hash::new(b"wrong-bundle-root")),
            },
        )
        .expect_err("bundle_root mismatch must be rejected");
        assert_eq!(err.status(), StatusCode::CONFLICT);
        assert!(err.message.contains("bundle_root does not match"));
        let err = authoritative_uploaded_model_status_from_query(
            &app,
            &UploadedModelStatusQuery {
                service_name: "web_portal".to_string(),
                weight_version: "v1".to_string(),
                model_id: None,
                model_name: Some("vision_model".to_string()),
                bundle_root: Some(Hash::new(b"wrong-bundle-root")),
            },
        )
        .expect_err("model-name status with mismatched bundle_root must be rejected");
        assert_eq!(err.status(), StatusCode::NOT_FOUND);
        assert!(err.message.contains("uploaded model status not found"));
        Ok(())
    })
}

#[test]
fn authoritative_uploaded_model_status_rejects_orphan_user_upload_artifact() {
    use iroha_core::state::World;

    let mut world = World::default();
    let service_name: Name = "web_portal".parse().expect("service name");
    world.soracloud_model_artifacts_mut_for_testing().insert(
        (service_name.as_ref().to_owned(), "artifact-1".to_string()),
        iroha_data_model::soracloud::SoraModelArtifactRecordV1 {
            schema_version: iroha_data_model::soracloud::SORA_MODEL_ARTIFACT_RECORD_VERSION_V1,
            service_name,
            service_version: "1.0.0".to_string(),
            model_name: "vision_model".to_string(),
            artifact_id: "artifact-1".to_string(),
            training_job_id: "artifact-1".to_string(),
            weight_version: Some("v1".to_string()),
            source_provenance: Some(SoraModelProvenanceRefV1 {
                kind: SoraModelProvenanceKindV1::UserUpload,
                id: "orphan-upload".to_string(),
            }),
            weight_artifact_hash: Hash::new(b"weights"),
            dataset_ref: "hf://repo".to_string(),
            training_config_hash: Hash::new(b"cfg"),
            reproducibility_hash: Hash::new(b"repro"),
            provenance_attestation_hash: Hash::new(b"prov"),
            registered_sequence: 11,
            consumed_by_version: Some("v1".to_string()),
            chunk_manifest_root: Some(Hash::new(b"chunk-manifest-root")),
        },
    );

    let app = mk_app_state_for_tests_with_world(world);
    let err = authoritative_uploaded_model_status_from_query(
        &app,
        &UploadedModelStatusQuery {
            service_name: "web_portal".to_string(),
            weight_version: "v1".to_string(),
            model_id: None,
            model_name: Some("vision_model".to_string()),
            bundle_root: None,
        },
    )
    .expect_err("artifact-only user upload status must not be authoritative");
    assert_eq!(err.status(), StatusCode::NOT_FOUND);
    assert!(err.message.contains("orphan-upload"));
}

#[test]
fn authoritative_uploaded_model_status_ignores_non_upload_artifacts() {
    use iroha_core::state::World;

    let payload = sample_uploaded_model_register_payload();
    let service_name = payload.bundle.service_name.clone();
    let mut world = World::default();
    world
        .soracloud_uploaded_model_bundles_mut_for_testing()
        .insert(
            (
                service_name.as_ref().to_owned(),
                payload.bundle.model_id.clone(),
                payload.bundle.weight_version.clone(),
            ),
            payload.bundle.clone(),
        );
    world.soracloud_model_artifacts_mut_for_testing().insert(
        (
            service_name.as_ref().to_owned(),
            "training-artifact".to_string(),
        ),
        iroha_data_model::soracloud::SoraModelArtifactRecordV1 {
            schema_version: iroha_data_model::soracloud::SORA_MODEL_ARTIFACT_RECORD_VERSION_V1,
            service_name: service_name.clone(),
            service_version: "1.0.0".to_string(),
            model_name: payload.model_name.clone(),
            artifact_id: "training-artifact".to_string(),
            training_job_id: payload.bundle.model_id.clone(),
            weight_version: Some(payload.bundle.weight_version.clone()),
            source_provenance: Some(SoraModelProvenanceRefV1 {
                kind: SoraModelProvenanceKindV1::TrainingJob,
                id: payload.bundle.model_id.clone(),
            }),
            weight_artifact_hash: Hash::new(b"weights"),
            dataset_ref: "dataset://train".to_string(),
            training_config_hash: Hash::new(b"cfg"),
            reproducibility_hash: Hash::new(b"repro"),
            provenance_attestation_hash: Hash::new(b"prov"),
            registered_sequence: 11,
            consumed_by_version: Some(payload.bundle.weight_version.clone()),
            chunk_manifest_root: None,
        },
    );

    let app = mk_app_state_for_tests_with_world(world);
    let response = authoritative_uploaded_model_status_response(
        &app,
        service_name.as_ref(),
        &payload.bundle.model_id,
        &payload.bundle.weight_version,
    )
    .expect("uploaded bundle status should still resolve");
    assert!(
        response.artifact.is_none(),
        "training-job artifacts must not be projected as uploaded-model artifacts"
    );
}

#[test]
fn authoritative_uploaded_model_status_rejects_malformed_queries() {
    use iroha_core::state::World;

    let app = mk_app_state_for_tests_with_world(World::default());
    let assert_bad_request = |query: UploadedModelStatusQuery, expected: &str| {
        let err = authoritative_uploaded_model_status_from_query(&app, &query)
            .expect_err("malformed uploaded-model status query must fail");
        assert_eq!(err.status(), StatusCode::BAD_REQUEST);
        assert!(
            err.message.contains(expected),
            "expected `{expected}` in `{}`",
            err.message
        );
    };

    assert_bad_request(
        UploadedModelStatusQuery {
            service_name: "web portal".to_string(),
            weight_version: "v1".to_string(),
            model_id: Some("upload-1".to_string()),
            model_name: None,
            bundle_root: None,
        },
        "invalid service_name",
    );
    assert_bad_request(
        UploadedModelStatusQuery {
            service_name: "web_portal".to_string(),
            weight_version: "v1 shadow".to_string(),
            model_id: Some("upload-1".to_string()),
            model_name: None,
            bundle_root: None,
        },
        "weight_version must not contain whitespace",
    );
    assert_bad_request(
        UploadedModelStatusQuery {
            service_name: "web_portal".to_string(),
            weight_version: "v1".to_string(),
            model_id: Some("upload 1".to_string()),
            model_name: None,
            bundle_root: None,
        },
        "job_id must not contain whitespace",
    );
    assert_bad_request(
        UploadedModelStatusQuery {
            service_name: "web_portal".to_string(),
            weight_version: "v1".to_string(),
            model_id: None,
            model_name: Some("vision model".to_string()),
            bundle_root: None,
        },
        "invalid model_name",
    );
    assert_bad_request(
        UploadedModelStatusQuery {
            service_name: "web_portal".to_string(),
            weight_version: "v1".to_string(),
            model_id: None,
            model_name: None,
            bundle_root: None,
        },
        "model_id or model_name must be provided",
    );
    assert_bad_request(
        UploadedModelStatusQuery {
            service_name: "web_portal".to_string(),
            weight_version: "v1".to_string(),
            model_id: Some("upload-1".to_string()),
            model_name: Some("vision_model".to_string()),
            bundle_root: None,
        },
        "exactly one of model_id or model_name",
    );
}

fn signed_state_mutation_request(
    payload: StateMutationRequest,
    key_pair: &KeyPair,
) -> SignedStateMutationRequest {
    let encoded =
        encode_state_mutation_signature_payload(&payload).expect("encode state mutation payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedStateMutationRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_fhe_job_run_request(
    payload: FheJobRunPayload,
    key_pair: &KeyPair,
) -> SignedFheJobRunRequest {
    let encoded =
        encode_fhe_job_run_signature_payload(&payload).expect("encode fhe job run payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedFheJobRunRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_training_job_start_request(
    payload: TrainingJobStartPayload,
    key_pair: &KeyPair,
) -> SignedTrainingJobStartRequest {
    let encoded = encode_training_job_start_signature_payload(&payload)
        .expect("encode training start payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedTrainingJobStartRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_training_job_checkpoint_request(
    payload: TrainingJobCheckpointPayload,
    key_pair: &KeyPair,
) -> SignedTrainingJobCheckpointRequest {
    let encoded = encode_training_job_checkpoint_signature_payload(&payload)
        .expect("encode training checkpoint payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedTrainingJobCheckpointRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_training_job_retry_request(
    payload: TrainingJobRetryPayload,
    key_pair: &KeyPair,
) -> SignedTrainingJobRetryRequest {
    let encoded = encode_training_job_retry_signature_payload(&payload)
        .expect("encode training retry payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedTrainingJobRetryRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_model_weight_register_request(
    payload: ModelWeightRegisterPayload,
    key_pair: &KeyPair,
) -> SignedModelWeightRegisterRequest {
    let encoded = encode_model_weight_register_signature_payload(&payload)
        .expect("encode model weight register payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedModelWeightRegisterRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_model_weight_promote_request(
    payload: ModelWeightPromotePayload,
    key_pair: &KeyPair,
) -> SignedModelWeightPromoteRequest {
    let encoded = encode_model_weight_promote_signature_payload(&payload)
        .expect("encode model weight promote payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedModelWeightPromoteRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_model_weight_rollback_request(
    payload: ModelWeightRollbackPayload,
    key_pair: &KeyPair,
) -> SignedModelWeightRollbackRequest {
    let encoded = encode_model_weight_rollback_signature_payload(&payload)
        .expect("encode model weight rollback payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedModelWeightRollbackRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_model_artifact_register_request(
    payload: ModelArtifactRegisterPayload,
    key_pair: &KeyPair,
) -> SignedModelArtifactRegisterRequest {
    let encoded = encode_model_artifact_register_signature_payload(&payload)
        .expect("encode model artifact register payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedModelArtifactRegisterRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn sample_uploaded_model_register_payload() -> UploadedModelRegisterPayload {
    let public_key_bytes = vec![7u8; 32];
    let wrapped_key_ciphertext = vec![10u8; 48];
    UploadedModelRegisterPayload {
        bundle: SoraUploadedModelBundleV1 {
            schema_version: iroha_data_model::soracloud::SORA_UPLOADED_MODEL_BUNDLE_VERSION_V1,
            service_name: "web_portal".parse().expect("service name"),
            model_id: "upload-1".to_string(),
            weight_version: "v1".to_string(),
            family: "decoder-only".to_string(),
            modalities: vec!["text".to_string()],
            plaintext_root: Hash::new(b"plaintext-root"),
            runtime_format: SoraUploadedModelRuntimeFormatV1::HuggingFaceSafetensors,
            bundle_root: Hash::new(b"bundle-root"),
            sorafs_manifest_digest:
                iroha_data_model::sorafs::pin_registry::ManifestDigest::new([0xA5; 32]),
            chunk_count: 1,
            plaintext_bytes: 16,
            ciphertext_bytes: 24,
            chunk_manifest_root: Hash::new(b"chunk-manifest-root"),
            upload_recipient: iroha_data_model::soracloud::SoraUploadedModelEncryptionRecipientV1 {
                schema_version: iroha_data_model::soracloud::SORA_UPLOADED_MODEL_ENCRYPTION_RECIPIENT_VERSION_V1,
                key_id: "soracloud-upload".to_string(),
                key_version: NonZeroU32::new(1).expect("non-zero key version"),
                kem: iroha_data_model::soracloud::SoraUploadedModelKeyEncapsulationV1::X25519HkdfSha256,
                aead: iroha_data_model::soracloud::SoraUploadedModelKeyWrapAeadV1::Aes256Gcm,
                public_key_bytes: public_key_bytes.clone(),
                public_key_fingerprint: Hash::new(public_key_bytes),
            },
            wrapped_bundle_key: iroha_data_model::soracloud::SoraUploadedModelWrappedKeyV1 {
                schema_version: iroha_data_model::soracloud::SORA_UPLOADED_MODEL_WRAPPED_KEY_VERSION_V1,
                recipient_key_id: "soracloud-upload".to_string(),
                recipient_key_version: NonZeroU32::new(1).expect("non-zero key version"),
                kem: iroha_data_model::soracloud::SoraUploadedModelKeyEncapsulationV1::X25519HkdfSha256,
                aead: iroha_data_model::soracloud::SoraUploadedModelKeyWrapAeadV1::Aes256Gcm,
                ephemeral_public_key: vec![8u8; 32],
                nonce: vec![9u8; 12],
                wrapped_key_ciphertext: wrapped_key_ciphertext.clone(),
                ciphertext_hash: Hash::new(wrapped_key_ciphertext),
                aad_digest: Hash::new(b"wrapped-aad"),
            },
            pricing_policy: SoraUploadedModelPricingPolicyV1 {
                storage_price: "0.000000001"
                    .parse()
                    .expect("canonical storage price"),
            },
            decryption_policy_ref: "policy-1".to_string(),
        },
        model_name: "vision_model".to_string(),
        artifact_id: "artifact-1".to_string(),
        weight_artifact_hash: Hash::new(b"weights"),
        dataset_ref: "dataset://upload".to_string(),
        training_config_hash: Hash::new(b"cfg"),
        reproducibility_hash: Hash::new(b"repro"),
        provenance_attestation_hash: Hash::new(b"prov"),
    }
}

fn sample_uploaded_model_pin_record(
    digest: ManifestDigest,
    content_length: u64,
    status: PinStatus,
) -> PinManifestRecord {
    let manifest: sorafs_manifest::ManifestV1 = norito::decode_from_bytes(include_bytes!(
        "../../../../../fixtures/sorafs_gateway/1.0.0/manifest_v1.to"
    ))
    .expect("decode canonical SoraFS fixture manifest");
    let root_cid = ManifestRootCid::try_from_slice(&manifest.root_cid)
        .expect("fixture manifest root CID must be canonical");
    let policy = PinPolicy {
        min_replicas: 1,
        storage_class: StorageClass::Warm,
        retention_epoch: u64::MAX,
    };
    let mut record = PinManifestRecord::new(
        digest,
        root_cid,
        ChunkerProfileHandle {
            profile_id: 1,
            namespace: "sorafs".to_string(),
            name: "sf1".to_string(),
            semver: "1.0.0".to_string(),
            multihash_code: 0x1e,
        },
        manifest.chunk_digest_sha3_256,
        manifest.por_root,
        content_length,
        policy,
        ALICE_ID.clone(),
        1,
        None,
        None,
        Metadata::default(),
    );
    match status {
        PinStatus::Pending => {}
        PinStatus::Approved(epoch) => record.approve(epoch, None),
        PinStatus::Retired(epoch) => record.retire(epoch, None),
    }
    record
}

fn insert_private_uploaded_model_execution_fixture(
    world: &mut iroha_core::state::World,
    payload: &UploadedModelRegisterPayload,
    input_artifact: &SoraPrivateModelArtifactRefV1,
    output_artifact: &SoraPrivateModelArtifactRefV1,
) {
    world
        .soracloud_uploaded_model_bundles_mut_for_testing()
        .insert(
            (
                payload.bundle.service_name.to_string(),
                payload.bundle.model_id.clone(),
                payload.bundle.weight_version.clone(),
            ),
            payload.bundle.clone(),
        );
    for (digest, content_length) in [
        (
            payload.bundle.sorafs_manifest_digest,
            payload.bundle.ciphertext_bytes,
        ),
        (
            input_artifact.sorafs_manifest_digest,
            input_artifact.ciphertext_bytes,
        ),
        (
            output_artifact.sorafs_manifest_digest,
            output_artifact.ciphertext_bytes,
        ),
    ] {
        world.pin_manifests_mut_for_testing().insert(
            digest,
            sample_uploaded_model_pin_record(digest, content_length, PinStatus::Approved(1)),
        );
    }
}

fn signed_uploaded_model_register_request(
    payload: UploadedModelRegisterPayload,
    key_pair: &KeyPair,
) -> SignedUploadedModelRegisterRequest {
    let bundle_encoded = encode_uploaded_model_register_bundle_signature_payload(&payload)
        .expect("encode uploaded model bundle payload");
    let finalize_encoded = encode_uploaded_model_register_finalize_signature_payload(&payload)
        .expect("encode uploaded model finalize payload");
    SignedUploadedModelRegisterRequest {
        payload,
        bundle_provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature: checked_test_signature(key_pair.private_key(), &bundle_encoded),
        },
        finalize_provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature: checked_test_signature(key_pair.private_key(), &finalize_encoded),
        },
    }
}

#[test]
fn uploaded_model_register_pin_gate_rejects_missing_inactive_or_mismatched_pin() {
    use iroha_core::state::World;

    let payload = sample_uploaded_model_register_payload();
    let digest = payload.bundle.sorafs_manifest_digest;
    let missing_app = mk_app_state_for_tests_with_world(World::default());
    let missing_err = require_active_sorafs_uploaded_model_pin(&missing_app, &payload.bundle)
        .expect_err("missing pin must fail before upload registration");
    assert_eq!(missing_err.status(), StatusCode::CONFLICT);
    assert!(missing_err.message.contains("is not registered"));

    for (status, expected_message) in [
        (PinStatus::Pending, "is not approved"),
        (PinStatus::Retired(3), "retired at epoch"),
    ] {
        let record =
            sample_uploaded_model_pin_record(digest, payload.bundle.ciphertext_bytes, status);
        let err = require_active_sorafs_uploaded_model_pin_record(&record, &payload.bundle)
            .expect_err("inactive pin must fail before upload registration");
        assert_eq!(err.status(), StatusCode::CONFLICT);
        assert!(err.message.contains(expected_message));
    }

    let digest_mismatch_record = sample_uploaded_model_pin_record(
        ManifestDigest::new([0xB6; 32]),
        payload.bundle.ciphertext_bytes,
        PinStatus::Approved(1),
    );
    let digest_mismatch_err =
        require_active_sorafs_uploaded_model_pin_record(&digest_mismatch_record, &payload.bundle)
            .expect_err("pin digest mismatch must fail before upload registration");
    assert_eq!(digest_mismatch_err.status(), StatusCode::CONFLICT);
    assert!(digest_mismatch_err.message.contains("record digest"));

    let length_mismatch_record = sample_uploaded_model_pin_record(
        digest,
        payload.bundle.ciphertext_bytes + 1,
        PinStatus::Approved(1),
    );
    let length_mismatch_err =
        require_active_sorafs_uploaded_model_pin_record(&length_mismatch_record, &payload.bundle)
            .expect_err("pin length mismatch must fail before upload registration");
    assert_eq!(length_mismatch_err.status(), StatusCode::CONFLICT);
    assert!(length_mismatch_err.message.contains("content_length"));
}

#[test]
fn private_uploaded_model_execute_requires_finalized_quantized_bundle_and_active_artifacts() {
    use iroha_core::state::World;

    let mut payload = sample_uploaded_model_register_payload();
    payload.bundle.runtime_format = SoraUploadedModelRuntimeFormatV1::DeterministicQuantizedCpuV1;
    let service_name = payload.bundle.service_name.clone();
    let input_artifact = SoraPrivateModelArtifactRefV1 {
        schema_version: iroha_data_model::soracloud::SORA_PRIVATE_MODEL_ARTIFACT_REF_VERSION_V1,
        sorafs_manifest_digest: ManifestDigest::new([0xC1; 32]),
        artifact_hash: Hash::new(b"encrypted-input"),
        ciphertext_bytes: 64,
        artifact_role: "input".to_string(),
    };
    let output_artifact = SoraPrivateModelArtifactRefV1 {
        schema_version: iroha_data_model::soracloud::SORA_PRIVATE_MODEL_ARTIFACT_REF_VERSION_V1,
        sorafs_manifest_digest: ManifestDigest::new([0xC2; 32]),
        artifact_hash: Hash::new(b"encrypted-output"),
        ciphertext_bytes: 96,
        artifact_role: "output".to_string(),
    };

    let mut world = World::default();
    insert_private_uploaded_model_execution_fixture(
        &mut world,
        &payload,
        &input_artifact,
        &output_artifact,
    );
    let app = mk_app_state_for_tests_with_world(world);

    let response = authoritative_private_uploaded_model_execute_response(
        &app,
        PrivateUploadedModelExecuteRequest {
            service_name: service_name.to_string(),
            weight_version: "v1".to_string(),
            model_id: Some("upload-1".to_string()),
            model_name: None,
            bundle_root: Some(payload.bundle.bundle_root),
            policy_id: "policy-1".to_string(),
            decryption_request_id: None,
            model: PrivateUploadedModelQuantizedCpuModelDto {
                input_len: 2,
                output_len: 1,
                weights_i8: vec![3, -2],
                bias_i32: vec![1],
                output_shift: 1,
                output_min: -16,
                output_max: 16,
            },
            plaintext_input_i32: vec![5, -3],
            input_artifact: input_artifact.clone(),
            output_artifact: output_artifact.clone(),
            emitted_sequence: 17,
        },
    )
    .expect("private uploaded model execution should produce receipt");

    assert_eq!(response.status.bundle.model_id, "upload-1");
    assert_eq!(response.receipt.policy_id, "policy-1");
    assert_eq!(response.receipt.input_artifact, input_artifact);
    assert_eq!(response.receipt.output_artifact, output_artifact);
    assert_eq!(response.receipt.emitted_sequence, 17);
    assert_ne!(
        response.receipt.input_commitment,
        response.receipt.output_commitment
    );
    assert_eq!(response.tx_instructions.len(), 1);
    assert_eq!(
        response.tx_instructions[0].wire_id,
        "iroha_data_model::isi::soracloud::RecordSoracloudPrivateUploadedModelExecutionReceipt"
    );
    assert!(
        !response.tx_instructions[0].payload_hex.is_empty(),
        "receipt instruction payload should be ready for client transaction submission"
    );
    response.receipt.validate().expect("receipt validates");

    let mut receipt_world = World::default();
    receipt_world
        .soracloud_private_uploaded_model_execution_receipts_mut_for_testing()
        .insert(response.receipt.receipt_id, response.receipt.clone());
    let receipt_app = mk_app_state_for_tests_with_world(receipt_world);
    let receipt_list = authoritative_private_uploaded_model_receipts_response(
        &receipt_app,
        PrivateUploadedModelReceiptQuery {
            receipt_id: Some(response.receipt.receipt_id),
            service_name: Some(service_name.to_string()),
            model_id: Some("upload-1".to_string()),
            weight_version: Some("v1".to_string()),
            limit: Some(1),
            count_mode: None,
        },
    )
    .expect("committed private receipt should be queryable");
    assert_eq!(receipt_list.returned_items, 1);
    assert_eq!(receipt_list.remaining_items, 0);
    assert!(!receipt_list.has_more);
    assert_eq!(receipt_list.count_mode, "bounded");
    assert_eq!(receipt_list.total, None);
    assert_eq!(receipt_list.receipts, vec![response.receipt]);

    let exact_receipts = authoritative_private_uploaded_model_receipts_response(
        &receipt_app,
        PrivateUploadedModelReceiptQuery {
            service_name: Some(service_name.to_string()),
            count_mode: Some("exact".to_string()),
            limit: Some(1),
            ..PrivateUploadedModelReceiptQuery::default()
        },
    )
    .expect("exact count mode should be accepted");
    assert_eq!(exact_receipts.count_mode, "exact");
    assert_eq!(exact_receipts.total, Some(1));

    let unknown_mode_receipts = authoritative_private_uploaded_model_receipts_response(
        &receipt_app,
        PrivateUploadedModelReceiptQuery {
            service_name: Some(service_name.to_string()),
            count_mode: Some("surprise".to_string()),
            limit: Some(1),
            ..PrivateUploadedModelReceiptQuery::default()
        },
    )
    .expect("unknown count mode should fall back to bounded");
    assert_eq!(unknown_mode_receipts.count_mode, "bounded");
    assert_eq!(unknown_mode_receipts.total, None);
}

#[test]
fn private_uploaded_model_execute_binds_committed_decryption_request() {
    use iroha_core::state::World;

    let mut payload = sample_uploaded_model_register_payload();
    payload.bundle.runtime_format = SoraUploadedModelRuntimeFormatV1::DeterministicQuantizedCpuV1;
    let policy = fixture_decryption_authority_policy();
    payload.bundle.decryption_policy_ref = policy.policy_name.to_string();
    let service_name = payload.bundle.service_name.clone();
    let input_artifact = SoraPrivateModelArtifactRefV1 {
        schema_version: iroha_data_model::soracloud::SORA_PRIVATE_MODEL_ARTIFACT_REF_VERSION_V1,
        sorafs_manifest_digest: ManifestDigest::new([0xD1; 32]),
        artifact_hash: Hash::new(b"encrypted-input-release"),
        ciphertext_bytes: 64,
        artifact_role: "input".to_string(),
    };
    let output_artifact = SoraPrivateModelArtifactRefV1 {
        schema_version: iroha_data_model::soracloud::SORA_PRIVATE_MODEL_ARTIFACT_REF_VERSION_V1,
        sorafs_manifest_digest: ManifestDigest::new([0xD2; 32]),
        artifact_hash: Hash::new(b"encrypted-output-release"),
        ciphertext_bytes: 96,
        artifact_role: "output".to_string(),
    };

    let mut decryption_request = fixture_decryption_request();
    decryption_request.request_id = "decrypt-upload-input".to_string();
    decryption_request.ciphertext_commitment = input_artifact.artifact_hash;
    let signer = checked_test_keypair(0x80);
    let record = SoraDecryptionRequestRecordV1 {
        schema_version: iroha_data_model::soracloud::SORA_DECRYPTION_REQUEST_RECORD_VERSION_V1,
        service_name: service_name.clone(),
        service_version: payload.bundle.weight_version.clone(),
        policy: policy.clone(),
        request: decryption_request.clone(),
        sequence: 11,
        signer: signer.public_key().clone(),
    };
    record
        .validate()
        .expect("fixture decryption record should validate");

    let mut world = World::default();
    insert_private_uploaded_model_execution_fixture(
        &mut world,
        &payload,
        &input_artifact,
        &output_artifact,
    );
    world
        .soracloud_decryption_request_records_mut_for_testing()
        .insert(
            (
                service_name.as_ref().to_owned(),
                decryption_request.request_id.clone(),
            ),
            record,
        );
    let app = mk_app_state_for_tests_with_world(world);

    let make_request =
        |input_artifact: SoraPrivateModelArtifactRefV1| PrivateUploadedModelExecuteRequest {
            service_name: service_name.to_string(),
            weight_version: payload.bundle.weight_version.clone(),
            model_id: Some(payload.bundle.model_id.clone()),
            model_name: None,
            bundle_root: Some(payload.bundle.bundle_root),
            policy_id: policy.policy_name.to_string(),
            decryption_request_id: Some(decryption_request.request_id.clone()),
            model: PrivateUploadedModelQuantizedCpuModelDto {
                input_len: 2,
                output_len: 1,
                weights_i8: vec![3, -2],
                bias_i32: vec![1],
                output_shift: 1,
                output_min: -16,
                output_max: 16,
            },
            plaintext_input_i32: vec![5, -3],
            input_artifact,
            output_artifact: output_artifact.clone(),
            emitted_sequence: 17,
        };

    let response = authoritative_private_uploaded_model_execute_response(
        &app,
        make_request(input_artifact.clone()),
    )
    .expect("committed matching decryption request should release private execution");
    assert_eq!(response.receipt.policy_id, policy.policy_name.to_string());
    assert_eq!(response.receipt.input_artifact, input_artifact);

    let mut mismatched_input = input_artifact.clone();
    mismatched_input.artifact_hash = Hash::new(b"different-encrypted-input");
    let mismatch =
        authoritative_private_uploaded_model_execute_response(&app, make_request(mismatched_input))
            .expect_err("ciphertext commitment mismatch must fail closed");
    assert_eq!(mismatch.status(), StatusCode::CONFLICT);
    assert!(
        mismatch.message.contains("ciphertext commitment"),
        "unexpected error: {}",
        mismatch.message
    );
}

#[test]
fn uploaded_model_register_signature_rejects_signer_mismatch() {
    let key_pair = checked_test_keypair(0x81);
    let other_key_pair = checked_test_keypair(0x82);
    let payload = sample_uploaded_model_register_payload();
    let finalize_encoded = encode_uploaded_model_register_finalize_signature_payload(&payload)
        .expect("encode uploaded model finalize payload");
    let mut request = signed_uploaded_model_register_request(payload, &key_pair);
    request.finalize_provenance = ManifestProvenance {
        signer: other_key_pair.public_key().clone(),
        signature: checked_test_signature(other_key_pair.private_key(), &finalize_encoded),
    };

    let err = verify_uploaded_model_register_signature(&request)
        .expect_err("mismatched upload register signers must fail");
    assert_eq!(err.status(), StatusCode::UNAUTHORIZED);
    assert!(err.message.contains("signers must match"));
}

#[test]
fn uploaded_model_register_signature_rejects_swapped_same_signer_provenances() {
    let key_pair = checked_test_keypair(0x83);
    let payload = sample_uploaded_model_register_payload();
    let bundle_encoded = encode_uploaded_model_register_bundle_signature_payload(&payload)
        .expect("encode uploaded model bundle payload");
    let finalize_encoded = encode_uploaded_model_register_finalize_signature_payload(&payload)
        .expect("encode uploaded model finalize payload");
    let request = SignedUploadedModelRegisterRequest {
        payload,
        bundle_provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature: checked_test_signature(key_pair.private_key(), &finalize_encoded),
        },
        finalize_provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature: checked_test_signature(key_pair.private_key(), &bundle_encoded),
        },
    };

    let err = verify_uploaded_model_register_signature(&request)
        .expect_err("swapped upload register provenances must fail");
    assert_eq!(err.status(), StatusCode::UNAUTHORIZED);
    assert!(
        err.message
            .contains("bundle provenance signature verification failed")
    );
}

#[test]
fn uploaded_model_register_signature_rejects_tampered_bundle_payload() {
    let key_pair = checked_test_keypair(0x84);
    let payload = sample_uploaded_model_register_payload();
    let mut request = signed_uploaded_model_register_request(payload, &key_pair);
    request.payload.bundle.model_id = "upload-replayed".to_string();

    let err = verify_uploaded_model_register_signature(&request)
        .expect_err("tampered upload bundle payload must fail");
    assert_eq!(err.status(), StatusCode::UNAUTHORIZED);
    assert!(
        err.message
            .contains("bundle provenance signature verification failed")
    );
}

#[test]
fn uploaded_model_register_signature_rejects_tampered_finalize_payload() {
    let key_pair = checked_test_keypair(0x85);
    let payload = sample_uploaded_model_register_payload();
    let mut request = signed_uploaded_model_register_request(payload, &key_pair);
    request.payload.dataset_ref = "dataset://replayed".to_string();

    let err = verify_uploaded_model_register_signature(&request)
        .expect_err("tampered upload finalize payload must fail");
    assert_eq!(err.status(), StatusCode::UNAUTHORIZED);
    assert!(
        err.message
            .contains("finalize provenance signature verification failed")
    );
}

fn signed_decryption_request(
    payload: DecryptionRequestPayload,
    key_pair: &KeyPair,
) -> SignedDecryptionRequest {
    let encoded = encode_decryption_request_signature_payload(&payload)
        .expect("encode decryption request payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedDecryptionRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_ciphertext_query_request(
    query: CiphertextQuerySpecV1,
    key_pair: &KeyPair,
) -> SignedCiphertextQueryRequest {
    let encoded =
        encode_ciphertext_query_signature_payload(&query).expect("encode ciphertext query payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedCiphertextQueryRequest {
        query,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_rollout_request(
    service_name: &str,
    rollout_handle: &str,
    healthy: bool,
    promote_to_percent: Option<u8>,
    governance_seed: &[u8],
    key_pair: &KeyPair,
) -> SignedRolloutAdvanceRequest {
    let payload = RolloutAdvancePayload {
        service_name: service_name.to_string(),
        rollout_handle: rollout_handle.to_string(),
        healthy,
        promote_to_percent,
        governance_tx_hash: Hash::new(governance_seed),
    };
    let encoded = encode_rollout_signature_payload(&payload).expect("encode rollout payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedRolloutAdvanceRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn fixture_agent_manifest() -> AgentApartmentManifestV1 {
    let mut manifest: AgentApartmentManifestV1 = load_json(&workspace_fixture(
        "fixtures/soracloud/agent_apartment_manifest_v1.json",
    ));
    manifest.policy_capabilities.push(
        "agent.autonomy.run"
            .parse::<Name>()
            .expect("valid capability"),
    );
    manifest.policy_capabilities.push(
        "agent.autonomy.allow"
            .parse::<Name>()
            .expect("valid capability"),
    );
    manifest.validate().expect("agent manifest should validate");
    manifest
}

fn fixture_agent_manifest_with_capabilities(
    apartment_name: &str,
    extra_capabilities: &[&str],
) -> AgentApartmentManifestV1 {
    let mut manifest = fixture_agent_manifest();
    manifest.apartment_name = apartment_name.parse().expect("valid apartment name");
    for capability in extra_capabilities {
        let parsed = capability.parse::<Name>().expect("valid capability");
        if !manifest.policy_capabilities.contains(&parsed) {
            manifest.policy_capabilities.push(parsed);
        }
    }
    manifest.validate().expect("agent manifest should validate");
    manifest
}

fn signed_agent_deploy_request(
    payload: AgentDeployPayload,
    key_pair: &KeyPair,
) -> SignedAgentDeployRequest {
    let encoded =
        encode_agent_deploy_signature_payload(&payload).expect("encode agent deploy payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedAgentDeployRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_agent_lease_renew_request(
    payload: AgentLeaseRenewPayload,
    key_pair: &KeyPair,
) -> SignedAgentLeaseRenewRequest {
    let encoded = encode_agent_lease_renew_signature_payload(&payload)
        .expect("encode agent lease renew payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedAgentLeaseRenewRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_agent_restart_request(
    payload: AgentRestartPayload,
    key_pair: &KeyPair,
) -> SignedAgentRestartRequest {
    let encoded =
        encode_agent_restart_signature_payload(&payload).expect("encode agent restart payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedAgentRestartRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_agent_policy_revoke_request(
    payload: AgentPolicyRevokePayload,
    key_pair: &KeyPair,
) -> SignedAgentPolicyRevokeRequest {
    let encoded = encode_agent_policy_revoke_signature_payload(&payload)
        .expect("encode agent policy revoke payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedAgentPolicyRevokeRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_agent_wallet_spend_request(
    payload: AgentWalletSpendPayload,
    key_pair: &KeyPair,
) -> SignedAgentWalletSpendRequest {
    let encoded = encode_agent_wallet_spend_signature_payload(&payload)
        .expect("encode agent wallet spend payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedAgentWalletSpendRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_agent_wallet_approve_request(
    payload: AgentWalletApprovePayload,
    key_pair: &KeyPair,
) -> SignedAgentWalletApproveRequest {
    let encoded = encode_agent_wallet_approve_signature_payload(&payload)
        .expect("encode agent wallet approve payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedAgentWalletApproveRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_agent_message_send_request(
    payload: AgentMessageSendPayload,
    key_pair: &KeyPair,
) -> SignedAgentMessageSendRequest {
    let encoded = encode_agent_message_send_signature_payload(&payload)
        .expect("encode agent message send payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedAgentMessageSendRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_agent_message_ack_request(
    payload: AgentMessageAckPayload,
    key_pair: &KeyPair,
) -> SignedAgentMessageAckRequest {
    let encoded = encode_agent_message_ack_signature_payload(&payload)
        .expect("encode agent message ack payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedAgentMessageAckRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_agent_artifact_allow_request(
    payload: AgentArtifactAllowPayload,
    key_pair: &KeyPair,
) -> SignedAgentArtifactAllowRequest {
    let encoded = encode_agent_artifact_allow_signature_payload(&payload)
        .expect("encode agent artifact allow payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedAgentArtifactAllowRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn signed_agent_autonomy_run_request(
    payload: AgentAutonomyRunPayload,
    key_pair: &KeyPair,
) -> SignedAgentAutonomyRunRequest {
    let encoded = encode_agent_autonomy_run_signature_payload(&payload)
        .expect("encode agent autonomy run payload");
    let signature = checked_test_signature(key_pair.private_key(), &encoded);
    SignedAgentAutonomyRunRequest {
        payload,
        provenance: ManifestProvenance {
            signer: key_pair.public_key().clone(),
            signature,
        },
    }
}

fn legacy_struct_layout_signature<T: Encode>(payload: &T, key_pair: &KeyPair) -> Signature {
    let encoded = norito::to_bytes(payload).expect("encode legacy struct-layout payload");
    checked_test_signature(key_pair.private_key(), &encoded)
}

#[test]
fn bundle_signature_payload_layout_is_canonical_layout() {
    let bundle = fixture_bundle("1.0.0");
    let encoded = encode_bundle_signature_payload(&bundle, &BTreeMap::new(), &BTreeMap::new())
        .expect("encode signature payload");
    let expected = iroha_data_model::soracloud::encode_bundle_with_materials_provenance_payload(
        &bundle,
        &BTreeMap::new(),
        &BTreeMap::new(),
    )
    .expect("encode canonical layout");
    assert_eq!(encoded, expected);
    assert_ne!(
        encoded,
        norito::to_bytes(&bundle).expect("encode legacy layout"),
        "bundle signatures must commit to the bundle-plus-materials payload, not the legacy raw bundle layout",
    );
}

#[test]
fn state_mutation_signature_payload_layout_is_canonical_layout() {
    let governance_tx_hash = Hash::new(b"governance");
    let payload = StateMutationRequest {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        key: "/state/private/records/1".to_owned(),
        operation: StateMutationOperation::Upsert,
        value_size_bytes: Some(3),
        value_payload_hex: Some("010203".to_string()),
        encryption: SoraStateEncryptionV1::ClientCiphertext,
        governance_tx_hash,
        fhe_input_admission_proof: None,
    };
    let payload_commitment = Hash::new([1_u8, 2, 3]);
    let encoded =
        encode_state_mutation_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.service_name.as_str(),
        payload.binding_name.as_str(),
        payload.key.as_str(),
        "upsert",
        payload.value_size_bytes,
        Some(payload_commitment),
        payload.encryption,
        governance_tx_hash,
        None::<SoracloudFheInputAdmissionProofV1>,
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn state_mutation_signature_payload_uses_delete_operation_label() {
    let governance_tx_hash = Hash::new(b"delete-governance");
    let payload = StateMutationRequest {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        key: "/state/private/records/1".to_owned(),
        operation: StateMutationOperation::Delete,
        value_size_bytes: None,
        value_payload_hex: None,
        encryption: SoraStateEncryptionV1::ClientCiphertext,
        governance_tx_hash,
        fhe_input_admission_proof: None,
    };
    let encoded =
        encode_state_mutation_signature_payload(&payload).expect("encode signature payload");
    let expected = norito::to_bytes(&(
        payload.service_name.as_str(),
        payload.binding_name.as_str(),
        payload.key.as_str(),
        "delete",
        None::<u64>,
        None::<Hash>,
        payload.encryption,
        governance_tx_hash,
        None::<SoracloudFheInputAdmissionProofV1>,
    ))
    .expect("encode canonical tuple");
    assert_eq!(encoded, expected);
}

#[test]
fn fhe_execution_policy_fixture_validates_bootstrap_digest_contract() {
    let param_set = fixture_fhe_param_set();
    let policy = fixture_fhe_execution_policy();

    assert!(
        policy.max_bootstrap_count > 0,
        "shared FHE policy fixture should exercise bootstrap-capable admission"
    );
    assert!(
        policy
            .bootstrap_key_zero_refresh_proof_statement_digest
            .is_some(),
        "bootstrap-capable fixture must bind the bootstrap proof statement digest"
    );
    policy
        .validate_for_param_set(&param_set)
        .expect("shared FHE policy fixture should validate against its parameter set");

    let mut missing_digest = policy.clone();
    missing_digest.bootstrap_key_zero_refresh_proof_statement_digest = None;
    let error = missing_digest
        .validate_for_param_set(&param_set)
        .expect_err(
            "bootstrap-capable fixture must reject a defaulted missing proof statement digest",
        );
    assert!(matches!(
        error,
        SoracloudManifestError::InvalidField {
            field: "bootstrap_key_zero_refresh_proof_statement_digest",
            ..
        }
    ));

    let mut stale_digest = policy.clone();
    stale_digest.max_bootstrap_count = 0;
    let error = stale_digest
        .validate_for_param_set(&param_set)
        .expect_err("zero-bootstrap fixture variants must reject stale proof statements");
    assert!(matches!(
        error,
        SoracloudManifestError::InvalidField {
            field: "bootstrap_key_zero_refresh_proof_statement_digest",
            ..
        }
    ));

    stale_digest.bootstrap_key_zero_refresh_proof_statement_digest = None;
    stale_digest
        .validate_for_param_set(&param_set)
        .expect("zero-bootstrap fixture variants may omit the proof statement digest");
}

fn signature_fhe_job_run_payload(governance_label: &[u8]) -> FheJobRunPayload {
    FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_fhe_job_spec(),
        policy: fixture_fhe_execution_policy(),
        param_set: fixture_fhe_param_set(),
        evaluation_keys: fixture_bfv_evaluation_key_bundle(),
        evaluation_key_refresh_transcript: fixture_full_bootstrap_evaluation_key_refresh_transcript(
        ),
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: None,
        full_bootstrap_circuit_artifacts: None,
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(governance_label),
    }
}

fn assert_fhe_job_run_signature_payload_is_canonical(payload: &FheJobRunPayload) -> Vec<u8> {
    let encoded = encode_fhe_job_run_signature_payload(payload).expect("encode signature payload");
    let expected = encode_fhe_job_run_provenance_payload(
        payload.service_name.as_str(),
        payload.binding_name.as_str(),
        payload.job.clone(),
        payload.policy.clone(),
        payload.param_set.clone(),
        payload.evaluation_keys.clone(),
        payload.evaluation_key_refresh_transcript.clone(),
        payload.public_key_proof.clone(),
        payload.bootstrap_key_zero_refresh_proof.clone(),
        payload.full_bootstrap_material_proof.clone(),
        payload.full_bootstrap_circuit_artifacts.clone(),
        payload.full_bootstrap_execution_proofs.clone(),
        payload.governance_tx_hash.clone(),
    )
    .expect("encode canonical payload");
    assert_eq!(encoded, expected);
    encoded
}

#[test]
fn fhe_job_run_signature_payload_layout_is_canonical_tuple() {
    let payload = signature_fhe_job_run_payload(b"governance");
    assert_fhe_job_run_signature_payload_is_canonical(&payload);
}

#[test]
fn fhe_job_run_signature_payload_binds_public_key_proof_option() {
    let mut payload = signature_fhe_job_run_payload(b"governance-with-public-key-proof");
    payload.public_key_proof = Some(sample_fhe_public_key_proof_for_policy(&payload.policy));
    let encoded = assert_fhe_job_run_signature_payload_is_canonical(&payload);

    payload.public_key_proof = None;
    let stripped = assert_fhe_job_run_signature_payload_is_canonical(&payload);
    assert_ne!(encoded, stripped);
}

#[test]
fn fhe_job_run_signature_payload_binds_bootstrap_key_proof_option() {
    let mut payload = signature_fhe_job_run_payload(b"governance-with-bootstrap-proof");
    payload.bootstrap_key_zero_refresh_proof = Some(sample_fhe_bootstrap_key_proof());
    let encoded = assert_fhe_job_run_signature_payload_is_canonical(&payload);

    payload.bootstrap_key_zero_refresh_proof = None;
    let stripped = assert_fhe_job_run_signature_payload_is_canonical(&payload);
    assert_ne!(encoded, stripped);
}

#[test]
fn fhe_job_run_signature_payload_binds_full_bootstrap_material_proof_option() {
    let mut payload =
        signature_fhe_job_run_payload(b"governance-with-full-bootstrap-material-proof");
    payload.full_bootstrap_material_proof = Some(sample_fhe_full_bootstrap_material_proof());
    let encoded = assert_fhe_job_run_signature_payload_is_canonical(&payload);

    payload.full_bootstrap_material_proof = None;
    let stripped = assert_fhe_job_run_signature_payload_is_canonical(&payload);
    assert_ne!(encoded, stripped);
}

#[test]
fn fhe_job_run_signature_payload_binds_full_bootstrap_artifact_option() {
    let mut payload = signature_fhe_job_run_payload(b"governance-with-full-bootstrap-artifacts");
    payload.full_bootstrap_circuit_artifacts = Some(valid_full_bootstrap_circuit_artifacts());
    let encoded = assert_fhe_job_run_signature_payload_is_canonical(&payload);

    payload.full_bootstrap_circuit_artifacts = None;
    let stripped = assert_fhe_job_run_signature_payload_is_canonical(&payload);
    assert_ne!(encoded, stripped);
}

#[test]
fn fhe_job_run_signature_payload_binds_full_bootstrap_execution_proof_vector() {
    let first_proof = sample_fhe_full_bootstrap_execution_proof();
    let second_proof = sample_fhe_full_bootstrap_execution_proof_with_statement(Hash::new(
        b"torii-full-bootstrap-execution-proof-statement-2",
    ));
    let mut payload =
        signature_fhe_job_run_payload(b"governance-with-full-bootstrap-execution-proof");
    payload.full_bootstrap_execution_proofs = vec![first_proof.clone(), second_proof.clone()];
    let encoded = assert_fhe_job_run_signature_payload_is_canonical(&payload);

    payload.full_bootstrap_execution_proofs.clear();
    let stripped = assert_fhe_job_run_signature_payload_is_canonical(&payload);
    assert_ne!(encoded, stripped);

    payload.evaluation_key_refresh_transcript = fixture_bfv_evaluation_key_refresh_transcript();
    payload.full_bootstrap_execution_proofs = vec![second_proof.clone(), first_proof.clone()];
    let swapped = assert_fhe_job_run_signature_payload_is_canonical(&payload);
    assert_ne!(encoded, swapped);

    payload.full_bootstrap_execution_proofs = vec![first_proof, second_proof.clone(), second_proof];
    let surplus = assert_fhe_job_run_signature_payload_is_canonical(&payload);
    assert_ne!(encoded, surplus);
}

#[test]
fn fhe_job_run_proof_preflight_rejects_execution_public_input_shape_replay() {
    let mut proof = sample_fhe_full_bootstrap_execution_proof();
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let envelope = norito::decode_from_bytes::<OpenVerifyEnvelope>(&proof.proof.proof.bytes)
        .expect("decode sample OpenVerifyEnvelope");
    let mut replay_envelope = envelope.clone();
    let mut open_proof = norito::decode_from_bytes::<StarkFriOpenProofV1>(&envelope.proof_bytes)
        .expect("decode sample STARK public-input wrapper");
    let statement = <[u8; Hash::LENGTH]>::from(proof.statement_hash);
    open_proof.public_inputs = vec![vec![statement], vec![statement]];
    replay_envelope.proof_bytes =
        norito::to_bytes(&open_proof).expect("encode replay-shaped STARK wrapper");
    replace_fhe_full_bootstrap_execution_open_verify_envelope(&mut proof, &replay_envelope);
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let policy = fixture_fhe_execution_policy_for_evaluation_material(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
    );
    let material_proof = sample_fhe_full_bootstrap_material_proof_for_policy_and_evaluation_keys(
        &policy,
        &evaluation_keys,
    );

    let mut payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys,
        evaluation_key_refresh_transcript,
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: None,
        full_bootstrap_material_proof: Some(material_proof),
        full_bootstrap_circuit_artifacts: Some(artifacts),
        full_bootstrap_execution_proofs: vec![proof],
        governance_tx_hash: Hash::new(b"governance-with-replay-shaped-execution-proof"),
    };
    attach_public_key_proof_for_policy(&mut payload);
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed replay-shaped payload still has a valid provenance signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("replay-shaped proof attachment must fail local Torii preflight");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message
            .contains("invalid full_bootstrap_execution_proofs[0]"),
        "unexpected error: {err:?}"
    );
}

fn assert_fhe_job_run_payload_rejects_placeholder_native_envelope(
    payload: FheJobRunPayload,
    expected_field: &str,
) {
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("signed placeholder-native-envelope payload still has a valid signature");

    let err = validate_fhe_job_run_proof_attachments(&payload)
        .expect_err("placeholder native proof envelope must fail Torii preflight");
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    assert!(
        err.message.contains(expected_field)
            && err.message.contains("placeholder or non-production text"),
        "unexpected error for {expected_field}: {err:?}"
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_placeholder_native_envelope_bytes() {
    let placeholder_native_envelope =
        b"\x00\xff\x80pending native stark proof before production\x81\xfe\x00";

    let mut public_key_payload = fixture_release_audited_full_bootstrap_payload(Hash::new(
        b"governance-with-placeholder-public-key-native-envelope",
    ));
    let public_key_proof = public_key_payload
        .public_key_proof
        .as_mut()
        .expect("fixture carries public-key proof");
    let public_key_envelope = open_verify_envelope_with_native_envelope_bytes(
        &public_key_proof.proof,
        placeholder_native_envelope,
    );
    replace_open_verify_envelope(&mut public_key_proof.proof, &public_key_envelope);
    assert_fhe_job_run_payload_rejects_placeholder_native_envelope(
        public_key_payload,
        "invalid public_key_proof",
    );

    let bootstrap_policy = fixture_fhe_execution_policy();
    let bootstrap_statement = bootstrap_policy
        .bootstrap_key_zero_refresh_proof_statement_digest
        .expect("fixture policy binds bootstrap-key proof statement");
    let mut bootstrap_key_proof =
        sample_fhe_bootstrap_key_proof_with_statement(bootstrap_statement);
    let bootstrap_key_envelope = open_verify_envelope_with_native_envelope_bytes(
        &bootstrap_key_proof.proof,
        placeholder_native_envelope,
    );
    replace_open_verify_envelope(&mut bootstrap_key_proof.proof, &bootstrap_key_envelope);
    let mut bootstrap_payload = FheJobRunPayload {
        service_name: "health_portal".to_owned(),
        binding_name: "private_state".to_owned(),
        job: fixture_full_bootstrap_job_spec(),
        policy: bootstrap_policy,
        param_set: fixture_fhe_param_set(),
        evaluation_keys: fixture_bfv_evaluation_key_bundle(),
        evaluation_key_refresh_transcript: fixture_bfv_evaluation_key_refresh_transcript(),
        public_key_proof: None,
        bootstrap_key_zero_refresh_proof: Some(bootstrap_key_proof),
        full_bootstrap_material_proof: None,
        full_bootstrap_circuit_artifacts: None,
        full_bootstrap_execution_proofs: Vec::new(),
        governance_tx_hash: Hash::new(b"governance-with-placeholder-bootstrap-key-native-envelope"),
    };
    attach_public_key_proof_for_policy(&mut bootstrap_payload);
    assert_fhe_job_run_payload_rejects_placeholder_native_envelope(
        bootstrap_payload,
        "invalid bootstrap_key_zero_refresh_proof",
    );

    let mut material_payload = fixture_release_audited_full_bootstrap_payload(Hash::new(
        b"governance-with-placeholder-material-native-envelope",
    ));
    let material_proof = material_payload
        .full_bootstrap_material_proof
        .as_mut()
        .expect("fixture carries full-bootstrap material proof");
    let material_envelope = open_verify_envelope_with_native_envelope_bytes(
        &material_proof.proof,
        placeholder_native_envelope,
    );
    replace_open_verify_envelope(&mut material_proof.proof, &material_envelope);
    assert_fhe_job_run_payload_rejects_placeholder_native_envelope(
        material_payload,
        "invalid full_bootstrap_material_proof",
    );

    let mut execution_payload = fixture_release_audited_full_bootstrap_payload(Hash::new(
        b"governance-with-placeholder-execution-native-envelope",
    ));
    let execution_proof = execution_payload
        .full_bootstrap_execution_proofs
        .first_mut()
        .expect("fixture carries full-bootstrap execution proof");
    let execution_envelope = open_verify_envelope_with_native_envelope_bytes(
        &execution_proof.proof,
        placeholder_native_envelope,
    );
    replace_fhe_full_bootstrap_execution_open_verify_envelope(execution_proof, &execution_envelope);
    assert_fhe_job_run_payload_rejects_placeholder_native_envelope(
        execution_payload,
        "invalid full_bootstrap_execution_proofs[0]",
    );
}

fn preflight_fhe_job_run_payload(governance_label: &[u8]) -> FheJobRunPayload {
    let mut payload = signature_fhe_job_run_payload(governance_label);
    payload.evaluation_key_refresh_transcript = fixture_bfv_evaluation_key_refresh_transcript();
    payload
}

fn assert_fhe_job_run_preflight_rejected(
    payload: FheJobRunPayload,
    expectation: &str,
    message_fragments: &[&str],
) {
    let key_pair = checked_test_keypair(0x90);
    let request = signed_fhe_job_run_request(payload.clone(), &key_pair);
    verify_fhe_job_run_signature(&request)
        .expect("mutated FHE job payload must retain a valid provenance signature");

    let err = validate_fhe_job_run_proof_attachments(&payload).expect_err(expectation);
    assert_eq!(err.status(), StatusCode::BAD_REQUEST);
    for fragment in message_fragments {
        assert!(
            err.message.contains(fragment),
            "expected `{fragment}` in {err:?}"
        );
    }
}

#[test]
fn fhe_job_run_proof_preflight_rejects_param_set_drift_without_attachments() {
    let mut payload = preflight_fhe_job_run_payload(b"governance-with-drifted-fhe-param-set");
    payload.param_set.parameter_digest = Hash::new(b"drifted-signed-fhe-param-set-without-proofs");
    assert_fhe_job_run_preflight_rejected(
        payload,
        "parameter drift must fail local Torii preflight",
        &[
            "invalid FHE parameter set",
            "does not match the registered BFV profile",
        ],
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_policy_param_set_drift_without_attachments() {
    let mut payload =
        preflight_fhe_job_run_payload(b"governance-with-drifted-fhe-policy-param-set");
    payload.policy.param_set = "drifted".parse().expect("valid parameter-set name");
    assert_fhe_job_run_preflight_rejected(
        payload,
        "policy parameter-set drift must fail local Torii preflight",
        &["invalid FHE execution policy", "policy references"],
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_job_policy_drift_without_attachments() {
    let mut payload = preflight_fhe_job_run_payload(b"governance-with-drifted-fhe-job-policy");
    payload.job.policy_name = "drifted".parse().expect("valid policy name");
    assert_fhe_job_run_preflight_rejected(
        payload,
        "job policy drift must fail local Torii preflight",
        &["invalid FHE job spec", "job references"],
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_evaluation_key_digest_drift_without_attachments() {
    let mut payload =
        preflight_fhe_job_run_payload(b"governance-with-drifted-fhe-evaluation-key-digest");
    payload.policy.evaluation_key_digest = Hash::new(b"drifted-signed-fhe-evaluation-key-digest");
    assert_fhe_job_run_preflight_rejected(
        payload,
        "evaluation-key digest drift must fail local Torii preflight",
        &["invalid FHE execution policy", "evaluation-key digest"],
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_refresh_transcript_digest_drift_without_attachments() {
    let mut payload =
        preflight_fhe_job_run_payload(b"governance-with-drifted-fhe-refresh-transcript-digest");
    payload.policy.evaluation_key_refresh_transcript_digest =
        Hash::new(b"drifted-signed-fhe-refresh-transcript-digest");
    assert_fhe_job_run_preflight_rejected(
        payload,
        "refresh transcript digest drift must fail local Torii preflight",
        &[
            "invalid FHE execution policy",
            "evaluation-key refresh transcript digest",
        ],
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_missing_public_key_statement_digest() {
    let mut payload =
        preflight_fhe_job_run_payload(b"governance-with-missing-public-key-statement");
    payload.policy.public_key_proof_statement_digest = None;
    assert_fhe_job_run_preflight_rejected(
        payload,
        "missing public-key statement digest must fail Torii preflight",
        &["public-key proof statement digest"],
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_public_key_statement_digest_drift() {
    let mut payload =
        preflight_fhe_job_run_payload(b"governance-with-drifted-public-key-statement");
    payload.policy.public_key_proof_statement_digest =
        Some(Hash::new(b"drifted-public-key-proof-statement"));
    assert_fhe_job_run_preflight_rejected(
        payload,
        "public-key statement digest drift must fail Torii preflight",
        &["public-key proof statement digest does not match"],
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_public_key_proof_statement_mismatch() {
    let mut payload = preflight_fhe_job_run_payload(b"governance-with-wrong-public-key-proof");
    payload.public_key_proof = Some(sample_fhe_public_key_proof());
    assert_fhe_job_run_preflight_rejected(
        payload,
        "public-key proof statement mismatch must fail Torii preflight",
        &["invalid public_key_proof", "statement hash mismatch"],
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_missing_required_public_key_proof() {
    let payload = preflight_fhe_job_run_payload(b"governance-without-public-key-proof");
    assert_fhe_job_run_preflight_rejected(
        payload,
        "missing public-key proof must fail Torii preflight",
        &["invalid public_key_proof", "requires public-key proof"],
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_bootstrap_statement_digest_drift_without_proof() {
    let mut payload = preflight_fhe_job_run_payload(b"governance-with-drifted-bootstrap-statement");
    payload.job = fixture_full_bootstrap_job_spec();
    payload
        .policy
        .bootstrap_key_zero_refresh_proof_statement_digest =
        Some(Hash::new(b"drifted-bootstrap-statement-digest"));
    assert_fhe_job_run_preflight_rejected(
        payload,
        "bootstrap statement drift must fail before missing-proof checks",
        &[
            "invalid FHE execution policy",
            "bootstrap-key proof statement digest does not match",
        ],
    );
}

#[test]
fn fhe_job_run_proof_preflight_rejects_full_bootstrap_statement_digest_drift_without_proof() {
    let artifacts = valid_full_bootstrap_circuit_artifacts();
    let evaluation_keys = fixture_full_bootstrap_evaluation_key_bundle(&artifacts);
    let evaluation_key_refresh_transcript =
        fixture_full_bootstrap_evaluation_key_refresh_transcript();
    let mut payload =
        preflight_fhe_job_run_payload(b"governance-with-drifted-full-bootstrap-statement");
    payload.job = fixture_full_bootstrap_job_spec();
    payload.policy = fixture_fhe_execution_policy_for_evaluation_material(
        &evaluation_keys,
        &evaluation_key_refresh_transcript,
    );
    payload
        .policy
        .full_bootstrap_material_proof_statement_digest =
        Some(Hash::new(b"drifted-full-bootstrap-statement-digest"));
    payload.evaluation_keys = evaluation_keys;
    payload.evaluation_key_refresh_transcript = evaluation_key_refresh_transcript;
    assert_fhe_job_run_preflight_rejected(
        payload,
        "full-bootstrap statement drift must fail before missing-proof checks",
        &[
            "invalid FHE execution policy",
            "full-bootstrap material proof statement digest does not match",
        ],
    );
}
