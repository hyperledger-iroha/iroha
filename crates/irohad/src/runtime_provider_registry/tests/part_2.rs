#[test]
fn transparency_leader_lease_catalog_and_resolution_are_exactly_scoped() {
    let mut config = default_runtime_config();
    config
        .torii
        .sorafs_storage
        .privacy_aggregates
        .leader_lease_provider = Some(
        iroha_config::parameters::actual::SorafsTransparencyRuntimeProviderBinding {
            handle: TRANSPARENCY_LEADER_LEASE_HANDLE.to_owned(),
            revision: TRANSPARENCY_LEADER_LEASE_QUALIFICATION.revision(),
            policy_digest: TRANSPARENCY_LEADER_LEASE_QUALIFICATION.policy_digest(),
        },
    );
    let projected = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project transparency leader-lease binding");
    let binding = projected
        .iter()
        .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::TransparencyLeaderLease)
        .expect("transparency leader-lease binding");
    assert_eq!(binding.handle(), TRANSPARENCY_LEADER_LEASE_HANDLE);
    assert_eq!(
        binding.revision(),
        Some(TRANSPARENCY_LEADER_LEASE_QUALIFICATION.revision())
    );
    assert_eq!(
        binding.policy_digest(),
        Some(TRANSPARENCY_LEADER_LEASE_QUALIFICATION.policy_digest())
    );

    let requested = IrohaRuntimeProviderBindingsV1 {
        chain_id: "production-chain".to_owned(),
        bindings: vec![binding.clone()],
    };
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&EmptyRegistry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)
    ));

    let provider: Arc<dyn sorafs_node::ProductionTransparencyLeaderLeaseProviderV1> =
        Arc::new(TransparencyLeaderLeaseProvider);
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default().with_transparency_leader_lease_provider(Arc::clone(&provider)),
    );
    let resolved = resolve_runtime_deps_from_bindings(&requested, Some(&registry))
        .expect("resolve requested transparency leader-lease dependency");
    assert!(resolved.transparency_leader_lease_provider.is_some());

    let unrequested = IrohaRuntimeProviderBindingsV1 {
        chain_id: "production-chain".to_owned(),
        bindings: Vec::new(),
    };
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default().with_transparency_leader_lease_provider(provider),
    );
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&unrequested, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::UnexpectedProviders)
    ));
}

#[test]
fn fenced_privacy_catalog_projects_two_exact_roles_from_one_binding() {
    let mut config = default_runtime_config();
    configure_fenced_privacy_runtime(&mut config);

    let projected = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project fused privacy runtime bindings");
    let fenced = projected
        .iter()
        .filter(|binding| {
            matches!(
                binding.slot(),
                IrohaRuntimeProviderSlotV1::FencedPrivacyPublisher
                    | IrohaRuntimeProviderSlotV1::FencedPrivacyHeadReader
            )
        })
        .collect::<Vec<_>>();

    assert_eq!(fenced.len(), 2);
    assert_eq!(
        fenced
            .iter()
            .map(|binding| binding.slot())
            .collect::<Vec<_>>(),
        vec![
            IrohaRuntimeProviderSlotV1::FencedPrivacyPublisher,
            IrohaRuntimeProviderSlotV1::FencedPrivacyHeadReader,
        ]
    );
    for binding in fenced {
        assert_eq!(binding.handle(), FENCED_PRIVACY_HANDLE);
        assert_eq!(
            binding.revision(),
            Some(FENCED_PRIVACY_QUALIFICATION.revision)
        );
        assert_eq!(
            binding.policy_digest(),
            Some(FENCED_PRIVACY_QUALIFICATION.policy_digest)
        );
    }

    let mut test_marked = config;
    test_marked
        .torii
        .sorafs_storage
        .privacy_aggregates
        .fenced_privacy_publisher
        .as_mut()
        .expect("configured fused runtime")
        .handle = "governance-cas:transparency:privacy-test".to_owned();
    assert!(matches!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&test_marked),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::FencedPrivacyPublisher
        ))
    ));
}

#[test]
fn fenced_privacy_resolution_requires_the_complete_role_pair() {
    let mut config = default_runtime_config();
    configure_fenced_privacy_runtime(&mut config);
    let mut requested = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project fused privacy runtime bindings");
    requested.bindings.retain(|binding| {
        matches!(
            binding.slot(),
            IrohaRuntimeProviderSlotV1::FencedPrivacyPublisher
                | IrohaRuntimeProviderSlotV1::FencedPrivacyHeadReader
        )
    });

    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, None),
        Err(IrohaRuntimeProviderRegistryErrorV1::MissingRegistry)
    ));
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&EmptyRegistry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)
    ));
    for (writer, reader) in [(true, false), (false, true)] {
        let runtime = Arc::new(FencedPrivacyRuntime::exact());
        let registry = FixedRegistry(fenced_privacy_dependencies(
            writer.then(|| Arc::clone(&runtime)),
            reader.then(|| Arc::clone(&runtime)),
        ));
        assert!(matches!(
            resolve_runtime_deps_from_bindings(&requested, Some(&registry)),
            Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)
        ));
    }

    let runtime = Arc::new(FencedPrivacyRuntime::exact());
    let registry = FixedRegistry(fenced_privacy_dependencies(
        Some(Arc::clone(&runtime)),
        Some(runtime),
    ));
    let resolved = resolve_runtime_deps_from_bindings(&requested, Some(&registry))
        .expect("resolve both exact fused privacy roles");
    assert!(resolved.sorafs_fenced_transparency_publisher.is_some());
    assert!(resolved.sorafs_fenced_transparency_head_reader.is_some());
    assert!(!resolved.is_empty());

    let mut incomplete_catalog = requested.clone();
    incomplete_catalog
        .bindings
        .retain(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::FencedPrivacyPublisher);
    let runtime = Arc::new(FencedPrivacyRuntime::exact());
    let registry = FixedRegistry(fenced_privacy_dependencies(Some(runtime), None));
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&incomplete_catalog, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)
    ));

    let mut conflicting_catalog = requested.clone();
    conflicting_catalog
        .bindings
        .iter_mut()
        .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::FencedPrivacyHeadReader)
        .expect("authenticated head-reader binding")
        .policy_digest = Some([0x92; 32]);
    let runtime = Arc::new(FencedPrivacyRuntime::exact());
    let registry = FixedRegistry(fenced_privacy_dependencies(
        Some(Arc::clone(&runtime)),
        Some(runtime),
    ));
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&conflicting_catalog, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let unrequested = IrohaRuntimeProviderBindingsV1 {
        chain_id: "production-chain".to_owned(),
        bindings: Vec::new(),
    };
    let runtime = Arc::new(FencedPrivacyRuntime::exact());
    let registry = FixedRegistry(fenced_privacy_dependencies(
        Some(Arc::clone(&runtime)),
        Some(runtime),
    ));
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&unrequested, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::UnexpectedProviders)
    ));
}

#[test]
fn fenced_privacy_resolution_rejects_substituted_stale_and_test_marked_roles() {
    let mut config = default_runtime_config();
    configure_fenced_privacy_runtime(&mut config);
    let mut requested = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project fused privacy runtime bindings");
    requested.bindings.retain(|binding| {
        matches!(
            binding.slot(),
            IrohaRuntimeProviderSlotV1::FencedPrivacyPublisher
                | IrohaRuntimeProviderSlotV1::FencedPrivacyHeadReader
        )
    });
    let exact = Arc::new(FencedPrivacyRuntime::exact());

    let substituted = Arc::new(FencedPrivacyRuntime {
        handle: "governance-cas:transparency:privacy-secondary",
        qualification: Some(FENCED_PRIVACY_QUALIFICATION),
    });
    let registry = FixedRegistry(fenced_privacy_dependencies(
        Some(substituted),
        Some(Arc::clone(&exact)),
    ));
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let stale = Arc::new(FencedPrivacyRuntime {
        handle: FENCED_PRIVACY_HANDLE,
        qualification: Some(
            sorafs_node::GovernanceDagRuntimeProviderQualificationV1::new(
                FENCED_PRIVACY_QUALIFICATION.revision + 1,
                FENCED_PRIVACY_QUALIFICATION.policy_digest,
            ),
        ),
    });
    let registry = FixedRegistry(fenced_privacy_dependencies(
        Some(Arc::clone(&exact)),
        Some(stale),
    ));
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));

    let test_marked = Arc::new(FencedPrivacyRuntime {
        handle: "governance-cas:transparency:privacy-test",
        qualification: Some(FENCED_PRIVACY_QUALIFICATION),
    });
    let registry = FixedRegistry(fenced_privacy_dependencies(
        Some(test_marked),
        Some(Arc::clone(&exact)),
    ));
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::TestProviderRejected)
    ));

    let unavailable = Arc::new(FencedPrivacyRuntime {
        handle: FENCED_PRIVACY_HANDLE,
        qualification: None,
    });
    let registry = FixedRegistry(fenced_privacy_dependencies(
        Some(Arc::clone(&exact)),
        Some(unavailable),
    ));
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::Unavailable)
    ));
}

#[test]
fn provider_ingest_catalog_projects_independent_source_and_resolver_qualifications() {
    let mut config = default_runtime_config();
    configure_provider_ingest_runtime(&mut config);

    let bindings = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project provider-ingest provider bindings");
    let source = bindings
        .iter()
        .find(|binding| {
            binding.slot() == IrohaRuntimeProviderSlotV1::ProviderIngestAuthenticatedSource
        })
        .expect("source-pool binding");
    assert_eq!(
        source.handle(),
        "network://sorafs/provider-ingest/source-primary"
    );
    assert_eq!(source.revision(), Some(5));
    assert_eq!(source.policy_digest(), Some([0xB1; 32]));
    assert_eq!(
        source.provider_ingest_source_limits(),
        Some(ProviderIngestSourceLimitsV1 {
            operation_timeout_ms: 30_000,
            max_content_bytes: config.torii.sorafs_storage.max_capacity_bytes.0,
            max_source_providers: 1_024,
            max_concurrent_streams: u32::try_from(config.torii.sorafs_storage.max_parallel_fetches)
                .expect("configured parallel-fetch bound fits u32"),
        })
    );

    let resolver = bindings
        .iter()
        .find(|binding| {
            binding.slot() == IrohaRuntimeProviderSlotV1::ProviderIngestCompletionSignerResolver
        })
        .expect("signer-resolver binding");
    assert_eq!(
        resolver.handle(),
        "hsm://sorafs/provider-ingest/resolver-primary"
    );
    assert_eq!(resolver.revision(), Some(6));
    assert_eq!(resolver.policy_digest(), Some([0xB2; 32]));
    assert_ne!(source.revision(), resolver.revision());
    assert_ne!(source.policy_digest(), resolver.policy_digest());

    let signer = bindings
        .iter()
        .find(|binding| {
            binding.slot() == IrohaRuntimeProviderSlotV1::ProviderIngestCompletionSigner
        })
        .expect("leaf completion-signer binding");
    assert_eq!(
        signer.handle(),
        "pkcs11://sorafs/provider-ingest/signer-primary"
    );
    assert_eq!(signer.revision(), Some(3));
    assert_eq!(signer.policy_digest(), Some([0xA2; 32]));
    assert_ne!(resolver.revision(), signer.revision());
    assert_ne!(resolver.policy_digest(), signer.policy_digest());
    assert_eq!(
        resolver.provider_ingest_signer_binding(),
        signer.provider_ingest_signer_binding(),
        "resolver and leaf roles pin one exact algorithm/key/policy binding"
    );
    let detailed = signer
        .provider_ingest_signer_binding()
        .expect("exact completion-signer binding");
    assert_eq!(detailed.qualification.adapter_revision, 3);
    assert_eq!(
        detailed.qualification.signer_policy.policy_digest,
        [0xA2; 32]
    );
    assert_eq!(
        signer.provider_ingest_max_signed_transaction_bytes(),
        Some(1024 * 1024)
    );
    let checkpoint = bindings
        .iter()
        .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::ProviderIngestCheckpointStore)
        .expect("checkpoint-store binding");
    assert_eq!(
        checkpoint.provider_ingest_checkpoint_max_bytes(),
        Some(160 * 1024 * 1024)
    );

    let mut excessive_streams = config;
    excessive_streams.torii.sorafs_storage.max_parallel_fetches =
        usize::try_from(MAX_PROVIDER_INGEST_SOURCE_STREAMS_V1).expect("stream ceiling fits usize")
            + 1;
    assert!(matches!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&excessive_streams),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::ProviderIngestAuthenticatedSource
        ))
    ));
}

#[test]
fn provider_ingest_catalog_accepts_enabled_default_outbox_capacity() {
    let mut config = default_runtime_config();
    configure_provider_ingest_runtime(&mut config);
    let ingest = config
        .torii
        .sorafs_storage
        .provider_ingest_runtime
        .as_mut()
        .expect("configured provider ingest");
    ingest.outbox = iroha_config::parameters::actual::SorafsProviderIngestOutbox {
        max_active_entries: provider_ingest_outbox_defaults::MAX_ACTIVE_ENTRIES,
        max_terminal_entries: provider_ingest_outbox_defaults::MAX_TERMINAL_ENTRIES,
        max_attempts: provider_ingest_outbox_defaults::MAX_ATTEMPTS,
        checkpoint_max_bytes: provider_ingest_outbox_defaults::CHECKPOINT_MAX_BYTES,
        checkpoint_operation_timeout_ms:
            provider_ingest_outbox_defaults::CHECKPOINT_OPERATION_TIMEOUT_MS,
        source_lease_ttl_ms: provider_ingest_outbox_defaults::SOURCE_LEASE_TTL_MS,
        retry_base_delay_ms: provider_ingest_outbox_defaults::RETRY_BASE_DELAY_MS,
        retry_max_delay_ms: provider_ingest_outbox_defaults::RETRY_MAX_DELAY_MS,
        terminal_retention_blocks: provider_ingest_outbox_defaults::TERMINAL_RETENTION_BLOCKS,
        max_signed_transaction_bytes: provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES,
        max_status_page_size: provider_ingest_outbox_defaults::MAX_STATUS_PAGE_SIZE,
    };

    let bindings = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("enabled default provider-ingest outbox must project");
    assert_eq!(
        bindings
            .iter()
            .find(|binding| {
                binding.slot() == IrohaRuntimeProviderSlotV1::ProviderIngestCheckpointStore
            })
            .and_then(IrohaRuntimeProviderBindingV1::provider_ingest_checkpoint_max_bytes),
        Some(provider_ingest_outbox_defaults::CHECKPOINT_MAX_BYTES.0)
    );
    assert_eq!(
        bindings
            .iter()
            .find(|binding| {
                binding.slot() == IrohaRuntimeProviderSlotV1::ProviderIngestCompletionSigner
            })
            .and_then(IrohaRuntimeProviderBindingV1::provider_ingest_max_signed_transaction_bytes),
        Some(provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES.0)
    );
}

#[test]
fn provider_ingest_catalog_rejects_broker_incompatible_outbox_limits() {
    let mut exact = default_runtime_config();
    configure_provider_ingest_runtime(&mut exact);
    let exact_ingest = exact
        .torii
        .sorafs_storage
        .provider_ingest_runtime
        .as_mut()
        .expect("configured provider ingest");
    exact_ingest.max_source_jobs_per_tick = 1;
    let exact_outbox = &mut exact_ingest.outbox;
    exact_outbox.max_active_entries = 1;
    exact_outbox.max_terminal_entries = 1;
    exact_outbox.checkpoint_max_bytes =
        Bytes(provider_ingest_outbox_defaults::CHECKPOINT_MAX_BYTES_LIMIT);
    exact_outbox.max_signed_transaction_bytes =
        Bytes(provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_LIMIT);
    let exact_bindings = IrohaRuntimeProviderBindingsV1::try_from_config(&exact)
        .expect("stock broker ceilings must project");
    assert_eq!(
        exact_bindings
            .iter()
            .find(|binding| {
                binding.slot() == IrohaRuntimeProviderSlotV1::ProviderIngestCheckpointStore
            })
            .and_then(IrohaRuntimeProviderBindingV1::provider_ingest_checkpoint_max_bytes),
        Some(provider_ingest_outbox_defaults::CHECKPOINT_MAX_BYTES_LIMIT)
    );
    assert_eq!(
        exact_bindings
            .iter()
            .find(|binding| {
                binding.slot() == IrohaRuntimeProviderSlotV1::ProviderIngestCompletionSigner
            })
            .and_then(IrohaRuntimeProviderBindingV1::provider_ingest_max_signed_transaction_bytes),
        Some(provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_LIMIT)
    );

    let mut oversized_checkpoint = default_runtime_config();
    configure_provider_ingest_runtime(&mut oversized_checkpoint);
    oversized_checkpoint
        .torii
        .sorafs_storage
        .provider_ingest_runtime
        .as_mut()
        .expect("configured provider ingest")
        .outbox
        .checkpoint_max_bytes =
        Bytes(provider_ingest_outbox_defaults::CHECKPOINT_MAX_BYTES_LIMIT + 1);
    assert_eq!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&oversized_checkpoint),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::ProviderIngestCheckpointStore,
        ))
    );

    let mut oversized_transaction = default_runtime_config();
    configure_provider_ingest_runtime(&mut oversized_transaction);
    oversized_transaction
        .torii
        .sorafs_storage
        .provider_ingest_runtime
        .as_mut()
        .expect("configured provider ingest")
        .outbox
        .max_signed_transaction_bytes =
        Bytes(provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_LIMIT + 1);
    assert_eq!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&oversized_transaction),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::ProviderIngestCompletionSignerResolver,
        ))
    );

    let mut legacy_128_mib_transaction = default_runtime_config();
    configure_provider_ingest_runtime(&mut legacy_128_mib_transaction);
    let legacy_ingest = legacy_128_mib_transaction
        .torii
        .sorafs_storage
        .provider_ingest_runtime
        .as_mut()
        .expect("configured provider ingest");
    legacy_ingest.max_source_jobs_per_tick = 1;
    legacy_ingest.outbox.max_active_entries = 1;
    legacy_ingest.outbox.max_terminal_entries = 1;
    legacy_ingest.outbox.checkpoint_max_bytes =
        Bytes(provider_ingest_outbox_defaults::CHECKPOINT_MAX_BYTES_LIMIT);
    legacy_ingest.outbox.max_signed_transaction_bytes = Bytes(128 * 1024 * 1024);
    assert_eq!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&legacy_128_mib_transaction),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::ProviderIngestCompletionSignerResolver,
        )),
        "the former 128 MiB transaction limit must not project under a 192 MiB checkpoint"
    );

    let mut below_envelope_reserve = default_runtime_config();
    configure_provider_ingest_runtime(&mut below_envelope_reserve);
    below_envelope_reserve
        .torii
        .sorafs_storage
        .provider_ingest_runtime
        .as_mut()
        .expect("configured provider ingest")
        .outbox
        .max_signed_transaction_bytes =
        Bytes(provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_MIN - 1);
    assert_eq!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&below_envelope_reserve),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::ProviderIngestCompletionSignerResolver,
        ))
    );

    let mut exact_minimum = default_runtime_config();
    configure_provider_ingest_runtime(&mut exact_minimum);
    exact_minimum
        .torii
        .sorafs_storage
        .provider_ingest_runtime
        .as_mut()
        .expect("configured provider ingest")
        .outbox
        .max_signed_transaction_bytes =
        Bytes(provider_ingest_outbox_defaults::MAX_SIGNED_TRANSACTION_BYTES_MIN);
    IrohaRuntimeProviderBindingsV1::try_from_config(&exact_minimum)
        .expect("exact signed-transaction minimum must project");

    let mut impossible_aggregate = default_runtime_config();
    configure_provider_ingest_runtime(&mut impossible_aggregate);
    impossible_aggregate
        .torii
        .sorafs_storage
        .provider_ingest_runtime
        .as_mut()
        .expect("configured provider ingest")
        .outbox
        .max_active_entries = 128;
    assert_eq!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&impossible_aggregate),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::ProviderIngestCheckpointStore,
        )),
        "an aggregate outbox capacity above its checkpoint bound must fail projection"
    );
}

#[test]
fn provider_ingest_catalog_projects_retention_authority_binding() {
    let mut config = default_runtime_config();
    configure_provider_ingest_runtime(&mut config);
    let ingest = config
        .torii
        .sorafs_storage
        .provider_ingest_runtime
        .as_mut()
        .expect("configured provider ingest");
    ingest.finalized_archive.retention_authority = Some(
        iroha_config::parameters::actual::SorafsProviderIngestFinalizedArchiveRetentionAuthority {
            handle: "sealed://sorafs/provider-ingest/retention-primary".to_owned(),
            revision: 9,
            policy_digest: [0xC9; 32],
        },
    );
    let bindings = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project provider-ingest retention binding");
    let retention = bindings
        .iter()
        .find(|binding| {
            binding.slot() == IrohaRuntimeProviderSlotV1::ProviderIngestRetentionAuthority
        })
        .expect("retention-authority binding");
    assert_eq!(
        retention.handle(),
        "sealed://sorafs/provider-ingest/retention-primary"
    );
    assert_eq!(retention.revision(), Some(9));
    assert_eq!(retention.policy_digest(), Some([0xC9; 32]));
}

#[test]
fn reputation_catalog_projects_exact_retention_authority_binding() {
    let mut config = default_runtime_config();
    configure_reputation_runtime(&mut config);

    let bindings = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project reputation retention binding");
    let retention = bindings
        .iter()
        .find(|binding| {
            binding.slot()
                == IrohaRuntimeProviderSlotV1::ReputationFinalizedArchiveRetentionAuthority
        })
        .expect("reputation retention-authority binding");
    assert_eq!(
        retention.handle(),
        "sealed://sorafs/reputation/retention-primary"
    );
    assert_eq!(retention.revision(), Some(9));
    assert_eq!(retention.policy_digest(), Some([0xC9; 32]));
    for (slot, handle, revision, policy_digest) in [
        (
            IrohaRuntimeProviderSlotV1::ReputationJournalCheckpoint,
            "sealed://sorafs/reputation/journal-primary",
            1,
            [0x60; 32],
        ),
        (
            IrohaRuntimeProviderSlotV1::ReputationJournalTransactionSubmitter,
            "queue://sorafs/reputation/journal-primary",
            11,
            [0x61; 32],
        ),
        (
            IrohaRuntimeProviderSlotV1::ReputationThresholdSigner,
            "hsm://sorafs/reputation/threshold-primary",
            12,
            [0x62; 32],
        ),
        (
            IrohaRuntimeProviderSlotV1::ReputationGovernanceDag,
            "dag://sorafs/reputation/publisher-primary",
            13,
            [0x63; 32],
        ),
    ] {
        let binding = bindings
            .iter()
            .find(|binding| binding.slot() == slot)
            .expect("reputation runtime provider binding");
        assert_eq!(binding.handle(), handle);
        assert_eq!(binding.revision(), Some(revision));
        assert_eq!(binding.policy_digest(), Some(policy_digest));
    }

    let mut dormant = config;
    dormant
        .torii
        .sorafs_storage
        .reputation_runtime
        .as_mut()
        .expect("configured reputation runtime")
        .finalized_archive_retention_authority = None;
    assert!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&dormant)
            .expect("project dormant reputation runtime")
            .iter()
            .all(|binding| {
                binding.slot()
                    != IrohaRuntimeProviderSlotV1::ReputationFinalizedArchiveRetentionAuthority
            })
    );
}

#[test]
fn reputation_catalog_rejects_zero_public_qualification_bindings() {
    for mutation in 0..8 {
        let mut config = default_runtime_config();
        configure_reputation_runtime(&mut config);
        let reputation = config
            .torii
            .sorafs_storage
            .reputation_runtime
            .as_mut()
            .expect("configured reputation runtime");
        match mutation {
            0 => reputation.journal_checkpoint_provider_revision = 0,
            1 => reputation.journal_checkpoint_provider_policy_digest = [0; 32],
            2 => reputation.journal_transaction_submitter_revision = 0,
            3 => reputation.journal_transaction_submitter_policy_digest = [0; 32],
            4 => reputation.threshold_signer_revision = 0,
            5 => reputation.threshold_signer_policy_digest = [0; 32],
            6 => reputation.governance_dag_revision = 0,
            7 => reputation.governance_dag_policy_digest = [0; 32],
            _ => unreachable!(),
        }
        assert!(matches!(
            IrohaRuntimeProviderBindingsV1::try_from_config(&config),
            Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(_))
        ));
    }
}

fn reputation_checkpoint_request() -> IrohaRuntimeProviderBindingsV1 {
    IrohaRuntimeProviderBindingsV1 {
        chain_id: "reputation-checkpoint-registry-test".to_owned(),
        bindings: vec![
            IrohaRuntimeProviderBindingV1::try_new(
                IrohaRuntimeProviderSlotV1::ReputationJournalCheckpoint,
                REPUTATION_CHECKPOINT_HANDLE,
                Some(REPUTATION_CHECKPOINT_QUALIFICATION.revision()),
                Some(REPUTATION_CHECKPOINT_QUALIFICATION.policy_digest()),
            )
            .expect("valid reputation checkpoint binding"),
        ],
    }
}

fn resolve_reputation_checkpoint(
    requested: &IrohaRuntimeProviderBindingsV1,
    provider: ReputationJournalCheckpointProvider,
) -> Result<IrohaRuntimeDeps, IrohaRuntimeProviderRegistryErrorV1> {
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default()
            .with_sorafs_reputation_journal_checkpoint_provider(Arc::new(provider)),
    );
    resolve_runtime_deps_from_bindings(requested, Some(&registry))
}

#[test]
fn reputation_checkpoint_resolution_is_exactly_scoped_and_qualified() {
    let requested = reputation_checkpoint_request();
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&requested, Some(&EmptyRegistry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)
    ));
    assert!(
        resolve_reputation_checkpoint(&requested, ReputationJournalCheckpointProvider::exact(),)
            .is_ok()
    );

    let unrequested = IrohaRuntimeProviderBindingsV1 {
        chain_id: "reputation-checkpoint-registry-test".to_owned(),
        bindings: Vec::new(),
    };
    assert!(matches!(
        resolve_reputation_checkpoint(&unrequested, ReputationJournalCheckpointProvider::exact(),),
        Err(IrohaRuntimeProviderRegistryErrorV1::UnexpectedProviders)
    ));

    let mut substituted = ReputationJournalCheckpointProvider::exact();
    substituted.handle = "sealed://sorafs/reputation/substituted-checkpoint";
    assert!(matches!(
        resolve_reputation_checkpoint(&requested, substituted),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let mut stale = ReputationJournalCheckpointProvider::exact();
    stale.first = sorafs_node::reputation::runtime::ReputationRuntimeProviderQualificationV1::new(
        REPUTATION_CHECKPOINT_QUALIFICATION.revision(),
        [0xA5; 32],
    );
    assert!(matches!(
        resolve_reputation_checkpoint(&requested, stale),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let mut drifting = ReputationJournalCheckpointProvider::exact();
    drifting.later = Some(
        sorafs_node::reputation::runtime::ReputationRuntimeProviderQualificationV1::new(
            REPUTATION_CHECKPOINT_QUALIFICATION.revision(),
            [0xA6; 32],
        ),
    );
    assert!(matches!(
        resolve_reputation_checkpoint(&requested, drifting),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));

    let mut unavailable = ReputationJournalCheckpointProvider::exact();
    unavailable.load_error = Some(
        sorafs_node::reputation::runtime::ReputationJournalCheckpointExternalErrorV1::Unavailable,
    );
    assert!(matches!(
        resolve_reputation_checkpoint(&requested, unavailable),
        Err(IrohaRuntimeProviderRegistryErrorV1::Unavailable)
    ));

    let mut ambiguous = ReputationJournalCheckpointProvider::exact();
    ambiguous.load_error = Some(
        sorafs_node::reputation::runtime::ReputationJournalCheckpointExternalErrorV1::Ambiguous,
    );
    assert!(matches!(
        resolve_reputation_checkpoint(&requested, ambiguous),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));
}

#[test]
fn reputation_checkpoint_binding_rejects_non_v1_profile_and_test_handle() {
    for mutation in 0..2 {
        let mut config = default_runtime_config();
        configure_reputation_runtime(&mut config);
        let reputation = config
            .torii
            .sorafs_storage
            .reputation_runtime
            .as_mut()
            .expect("configured reputation runtime");
        if mutation == 0 {
            reputation.journal_checkpoint_provider_revision = 2;
        } else {
            reputation.journal_checkpoint_provider_handle =
                "sealed://sorafs/reputation/test-checkpoint".to_owned();
        }
        assert_eq!(
            IrohaRuntimeProviderBindingsV1::try_from_config(&config),
            Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                IrohaRuntimeProviderSlotV1::ReputationJournalCheckpoint,
            ))
        );
    }
}

#[test]
fn reputation_retention_projection_rejects_test_marked_and_stale_bindings() {
    for mutation in 0..3 {
        let mut config = default_runtime_config();
        configure_reputation_runtime(&mut config);
        let retention = config
            .torii
            .sorafs_storage
            .reputation_runtime
            .as_mut()
            .expect("configured reputation runtime")
            .finalized_archive_retention_authority
            .as_mut()
            .expect("configured reputation retention authority");
        match mutation {
            0 => {
                retention.handle = "sealed://sorafs/reputation/test-retention".to_owned();
            }
            1 => retention.revision = 0,
            2 => retention.policy_digest = [0; 32],
            _ => unreachable!(),
        }
        assert_eq!(
            IrohaRuntimeProviderBindingsV1::try_from_config(&config),
            Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                IrohaRuntimeProviderSlotV1::ReputationFinalizedArchiveRetentionAuthority,
            ))
        );
    }
}

#[test]
fn governance_service_catalog_projects_only_exact_public_provider_bindings() {
    let mut config = default_runtime_config();
    configure_governance_service(&mut config, "signed_http");

    let bindings = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project Governance DAG service provider bindings");
    let expected = [
        (
            IrohaRuntimeProviderSlotV1::GovernanceDagIpfsAuthenticator,
            GOVERNANCE_IPFS_HANDLE,
        ),
        (
            IrohaRuntimeProviderSlotV1::GovernanceDagHeadAuthenticator,
            GOVERNANCE_HEAD_HANDLE,
        ),
        (
            IrohaRuntimeProviderSlotV1::GovernanceDagCheckpointStore,
            GOVERNANCE_CHECKPOINT_HANDLE,
        ),
    ];
    for (slot, handle) in expected {
        let binding = bindings
            .iter()
            .find(|binding| binding.slot() == slot)
            .expect("projected Governance DAG service role");
        assert_eq!(binding.handle(), handle);
        assert_eq!(binding.revision(), Some(GOVERNANCE_QUALIFICATION.revision));
        assert_eq!(
            binding.policy_digest(),
            Some(GOVERNANCE_QUALIFICATION.policy_digest)
        );
        if matches!(
            slot,
            IrohaRuntimeProviderSlotV1::GovernanceDagIpfsAuthenticator
                | IrohaRuntimeProviderSlotV1::GovernanceDagHeadAuthenticator
        ) {
            assert_eq!(
                binding.governance_request_auth_public_key(),
                Some(governance_auth_public_key(handle))
            );
            assert_eq!(
                binding.governance_request_auth_max_body_bytes(),
                Some(
                    config
                        .torii
                        .sorafs_storage
                        .governance_dag_service
                        .max_request_bytes
                        .0
                )
            );
        } else {
            assert_eq!(binding.governance_request_auth_public_key(), None);
            assert_eq!(binding.governance_request_auth_max_body_bytes(), None);
        }
    }
}

#[test]
fn standalone_governance_service_projection_is_exact_and_mode_scoped() {
    let chain_id = iroha_data_model::ChainId::from("governance-service-projection");
    let signed_head = IrohaRuntimeProviderBindingsV1::try_from_governance_dag_service_projection(
        &chain_id,
        governance_service_projection(true),
    )
    .expect("project signed-head standalone service bindings");
    assert_eq!(signed_head.chain_id(), chain_id.to_string());
    assert_eq!(
        signed_head
            .iter()
            .map(IrohaRuntimeProviderBindingV1::slot)
            .collect::<Vec<_>>(),
        vec![
            IrohaRuntimeProviderSlotV1::GovernanceDagIpfsAuthenticator,
            IrohaRuntimeProviderSlotV1::GovernanceDagHeadAuthenticator,
            IrohaRuntimeProviderSlotV1::GovernanceDagCheckpointStore,
        ]
    );
    for binding in signed_head.iter().take(2) {
        assert_eq!(
            binding.governance_request_auth_max_body_bytes(),
            Some(65_536)
        );
        assert!(binding.governance_request_auth_public_key().is_some());
    }
    assert!(
        signed_head
            .iter()
            .all(|binding| { binding.slot() != IrohaRuntimeProviderSlotV1::GovernanceDagSigner })
    );

    let ipns = IrohaRuntimeProviderBindingsV1::try_from_governance_dag_service_projection(
        &chain_id,
        governance_service_projection(false),
    )
    .expect("project IPNS standalone service bindings");
    assert_eq!(
        ipns.iter()
            .map(IrohaRuntimeProviderBindingV1::slot)
            .collect::<Vec<_>>(),
        vec![
            IrohaRuntimeProviderSlotV1::GovernanceDagIpfsAuthenticator,
            IrohaRuntimeProviderSlotV1::GovernanceDagCheckpointStore,
        ]
    );
}

#[test]
fn standalone_governance_service_projection_rejects_invalid_public_bounds() {
    let chain_id = iroha_data_model::ChainId::from("governance-service-projection");
    let mut projection = governance_service_projection(true);
    projection.request_auth_max_body_bytes = 0;
    assert_eq!(
        IrohaRuntimeProviderBindingsV1::try_from_governance_dag_service_projection(
            &chain_id, projection,
        ),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::GovernanceDagIpfsAuthenticator,
        ))
    );
}

#[test]
fn governance_producer_catalog_projects_store_while_public_service_is_disabled() {
    let mut config = default_runtime_config();
    configure_governance_producer(&mut config);

    let bindings = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project signed local Governance DAG producer bindings");
    let signer = bindings
        .iter()
        .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::GovernanceDagSigner)
        .expect("producer signer binding");
    assert_eq!(signer.handle(), GOVERNANCE_SIGNER_HANDLE);
    assert_eq!(signer.revision(), Some(GOVERNANCE_QUALIFICATION.revision));
    assert_eq!(
        signer.policy_digest(),
        Some(GOVERNANCE_QUALIFICATION.policy_digest)
    );
    assert_eq!(
        signer.governance_dag_publisher_peer_id(),
        Some(GOVERNANCE_PUBLISHER_PEER_ID.as_bytes())
    );
    assert_eq!(
        signer.governance_dag_publisher_public_key(),
        Some(governance_signer_public_key(0x73))
    );
    let checkpoint_store = bindings
        .iter()
        .find(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::GovernanceDagCheckpointStore)
        .expect("producer checkpoint-store binding");
    assert_eq!(checkpoint_store.handle(), GOVERNANCE_CHECKPOINT_HANDLE);
    assert_eq!(
        checkpoint_store.revision(),
        Some(GOVERNANCE_QUALIFICATION.revision)
    );
    assert_eq!(
        checkpoint_store.policy_digest(),
        Some(GOVERNANCE_QUALIFICATION.policy_digest)
    );
    assert!(bindings.iter().all(|binding| {
        !matches!(
            binding.slot(),
            IrohaRuntimeProviderSlotV1::GovernanceDagIpfsAuthenticator
                | IrohaRuntimeProviderSlotV1::GovernanceDagHeadAuthenticator
        )
    }));
}

#[test]
fn governance_signer_resolution_rejects_substitution_staleness_and_drift() {
    let mut config = default_runtime_config();
    configure_governance_producer(&mut config);
    let mut requested = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project Governance DAG signer binding");
    requested
        .bindings
        .retain(|binding| binding.slot() == IrohaRuntimeProviderSlotV1::GovernanceDagSigner);
    assert_eq!(requested.bindings.len(), 1);

    let resolve = |signer: GovernanceSigner| {
        let registry = FixedRegistry(
            IrohaRuntimeDeps::default().with_sorafs_governance_dag_signer(Arc::new(signer)),
        );
        resolve_runtime_deps_from_bindings(&requested, Some(&registry))
    };

    let resolved =
        resolve(GovernanceSigner::exact()).expect("exact Governance DAG signer must resolve");
    assert!(resolved.sorafs_governance_dag_signer.is_some());

    let mut substituted_peer = GovernanceSigner::exact();
    substituted_peer.publisher_peer_id = b"12D3KooWGovernanceProducerSubstitute".to_vec();
    assert!(matches!(
        resolve(substituted_peer),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let mut substituted_key = GovernanceSigner::exact();
    substituted_key.key_pair = governance_signer_keypair(0x74);
    assert!(matches!(
        resolve(substituted_key),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let mut lying_key = GovernanceSigner::exact();
    lying_key.signing_key_pair = Some(governance_signer_keypair(0x74));
    assert!(matches!(
        resolve(lying_key),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let mut failed_sign = GovernanceSigner::exact();
    failed_sign.sign_error = true;
    assert!(matches!(
        resolve(failed_sign),
        Err(IrohaRuntimeProviderRegistryErrorV1::Unavailable)
    ));

    let mut failed_sign_with_drift = GovernanceSigner::exact();
    failed_sign_with_drift.sign_error = true;
    failed_sign_with_drift.later_public_key = Some(governance_signer_public_key(0x75));
    assert!(matches!(
        resolve(failed_sign_with_drift),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));

    let mut substituted_handle = GovernanceSigner::exact();
    substituted_handle.handle = "hsm://governance/producer-signer-secondary";
    assert!(matches!(
        resolve(substituted_handle),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let mut stale = GovernanceSigner::exact();
    stale.first_qualification = sorafs_node::GovernanceDagRuntimeProviderQualificationV1::new(
        GOVERNANCE_QUALIFICATION.revision + 1,
        GOVERNANCE_QUALIFICATION.policy_digest,
    );
    assert!(matches!(
        resolve(stale),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));

    let mut qualification_drift = GovernanceSigner::exact();
    qualification_drift.later_qualification = Some(
        sorafs_node::GovernanceDagRuntimeProviderQualificationV1::new(
            GOVERNANCE_QUALIFICATION.revision + 1,
            GOVERNANCE_QUALIFICATION.policy_digest,
        ),
    );
    assert!(matches!(
        resolve(qualification_drift),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));

    let mut handle_drift = GovernanceSigner::exact();
    handle_drift.later_handle = Some("hsm://governance/producer-signer-secondary");
    assert!(matches!(
        resolve(handle_drift),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));

    let mut peer_drift = GovernanceSigner::exact();
    peer_drift.later_publisher_peer_id = Some(b"12D3KooWGovernanceProducerRotated".to_vec());
    assert!(matches!(
        resolve(peer_drift),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));

    let mut key_drift = GovernanceSigner::exact();
    key_drift.later_public_key = Some(governance_signer_public_key(0x75));
    assert!(matches!(
        resolve(key_drift),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));
}

#[test]
fn governance_signer_catalog_rejects_unqualified_manual_actual_config() {
    let mut config = default_runtime_config();
    configure_governance_producer(&mut config);
    let storage = &mut config.torii.sorafs_storage;
    storage.governance_dag_signer_revision = None;
    storage.governance_dag_signer_policy_digest = None;

    assert_eq!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&config),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::GovernanceDagSigner,
        ))
    );

    let mut missing_peer = default_runtime_config();
    configure_governance_producer(&mut missing_peer);
    missing_peer
        .torii
        .sorafs_storage
        .governance_dag_publisher_peer_id = None;
    assert_eq!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&missing_peer),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::GovernanceDagSigner,
        ))
    );

    let mut invalid_key = default_runtime_config();
    configure_governance_producer(&mut invalid_key);
    invalid_key
        .torii
        .sorafs_storage
        .governance_dag_publisher_public_key_hex = Some("00".repeat(32));
    assert_eq!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&invalid_key),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::GovernanceDagSigner,
        ))
    );

    let mut missing_directory = default_runtime_config();
    configure_governance_producer(&mut missing_directory);
    missing_directory.torii.sorafs_storage.governance_dag_dir = None;
    assert_eq!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&missing_directory),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::GovernanceDagSigner,
        ))
    );

    let mut disabled_storage = default_runtime_config();
    configure_governance_producer(&mut disabled_storage);
    disabled_storage.torii.sorafs_storage.enabled = false;
    assert_eq!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&disabled_storage),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::GovernanceDagSigner,
        ))
    );
}

#[test]
fn governance_producer_catalog_rejects_missing_partial_and_dormant_store_bindings() {
    for (label, handle, revision, policy_digest) in [
        ("missing", None, None, None),
        (
            "handle only",
            Some(GOVERNANCE_CHECKPOINT_HANDLE.to_owned()),
            None,
            None,
        ),
        (
            "missing policy",
            Some(GOVERNANCE_CHECKPOINT_HANDLE.to_owned()),
            Some(GOVERNANCE_QUALIFICATION.revision),
            None,
        ),
    ] {
        let mut config = default_runtime_config();
        configure_governance_producer(&mut config);
        let service = &mut config.torii.sorafs_storage.governance_dag_service;
        service.checkpoint_store_handle = handle;
        service.checkpoint_store_revision = revision;
        service.checkpoint_store_policy_digest = policy_digest;
        assert!(
            matches!(
                IrohaRuntimeProviderBindingsV1::try_from_config(&config),
                Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
                    IrohaRuntimeProviderSlotV1::GovernanceDagCheckpointStore
                ))
            ),
            "{label} producer store binding must fail"
        );
    }

    let mut dormant = default_runtime_config();
    let service = &mut dormant.torii.sorafs_storage.governance_dag_service;
    service.checkpoint_store_handle = Some(GOVERNANCE_CHECKPOINT_HANDLE.to_owned());
    service.checkpoint_store_revision = Some(GOVERNANCE_QUALIFICATION.revision);
    service.checkpoint_store_policy_digest = Some(GOVERNANCE_QUALIFICATION.policy_digest);
    assert!(matches!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&dormant),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::GovernanceDagCheckpointStore
        ))
    ));
}

#[test]
fn governance_producer_catalog_rejects_disabled_service_authentication_bindings() {
    let mut config = default_runtime_config();
    configure_governance_producer(&mut config);
    let service = &mut config.torii.sorafs_storage.governance_dag_service;
    service.ipfs_authenticator_handle = Some(GOVERNANCE_IPFS_HANDLE.to_owned());
    service.ipfs_authenticator_revision = Some(GOVERNANCE_QUALIFICATION.revision);
    service.ipfs_authenticator_policy_digest = Some(GOVERNANCE_QUALIFICATION.policy_digest);

    assert!(matches!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&config),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::GovernanceDagIpfsAuthenticator
        ))
    ));
}

#[test]
fn governance_service_catalog_rejects_incomplete_or_test_marked_bindings() {
    let mut incomplete = default_runtime_config();
    incomplete
        .torii
        .sorafs_storage
        .governance_dag_service
        .enabled = true;
    assert!(matches!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&incomplete),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::GovernanceDagIpfsAuthenticator
        ))
    ));

    let mut test_marked = default_runtime_config();
    configure_governance_service(&mut test_marked, "signed_http");
    test_marked
        .torii
        .sorafs_storage
        .governance_dag_service
        .checkpoint_store_handle = Some("kms://governance/checkpoint-test".to_owned());
    assert!(matches!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&test_marked),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::GovernanceDagCheckpointStore
        ))
    ));
}

#[test]
fn governance_service_resolution_rejects_missing_and_unrequested_adapters() {
    let mut signed_http = default_runtime_config();
    configure_governance_service(&mut signed_http, "signed_http");
    let mut signed_http_bindings = IrohaRuntimeProviderBindingsV1::try_from_config(&signed_http)
        .expect("project signed-head Governance DAG bindings");
    signed_http_bindings.bindings.retain(|binding| {
        matches!(
            binding.slot(),
            IrohaRuntimeProviderSlotV1::GovernanceDagIpfsAuthenticator
                | IrohaRuntimeProviderSlotV1::GovernanceDagHeadAuthenticator
                | IrohaRuntimeProviderSlotV1::GovernanceDagCheckpointStore
        )
    });

    let missing_head = FixedRegistry(governance_service_dependencies(false));
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&signed_http_bindings, Some(&missing_head)),
        Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)
    ));
    let complete = FixedRegistry(governance_service_dependencies(true));
    resolve_runtime_deps_from_bindings(&signed_http_bindings, Some(&complete))
        .expect("resolve the complete signed-head adapter set");

    let mut substituted_dependencies = governance_service_dependencies(true);
    substituted_dependencies.sorafs_governance_dag_ipfs_authenticator = Some(Arc::new(
        GovernanceAuthenticator::new(GOVERNANCE_IPFS_HANDLE).with_key_from(GOVERNANCE_HEAD_HANDLE),
    ));
    let substituted = FixedRegistry(substituted_dependencies);
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&signed_http_bindings, Some(&substituted)),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let mut ipns = default_runtime_config();
    configure_governance_service(&mut ipns, "ipns");
    let mut ipns_bindings = IrohaRuntimeProviderBindingsV1::try_from_config(&ipns)
        .expect("project IPNS Governance DAG bindings");
    ipns_bindings.bindings.retain(|binding| {
        matches!(
            binding.slot(),
            IrohaRuntimeProviderSlotV1::GovernanceDagIpfsAuthenticator
                | IrohaRuntimeProviderSlotV1::GovernanceDagHeadAuthenticator
                | IrohaRuntimeProviderSlotV1::GovernanceDagCheckpointStore
        )
    });
    assert!(ipns_bindings.iter().all(
        |binding| binding.slot() != IrohaRuntimeProviderSlotV1::GovernanceDagHeadAuthenticator
    ));
    let unexpected_head = FixedRegistry(governance_service_dependencies(true));
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&ipns_bindings, Some(&unexpected_head)),
        Err(IrohaRuntimeProviderRegistryErrorV1::UnexpectedProviders)
    ));
}

#[test]
fn native_signer_config_projection_preserves_every_public_identity_field() {
    let proof = ProofOutcomeTestSigner::new();
    let repair = RepairTestSigner::new();
    let reserve = ReserveTestSigner::new();
    let orderbook = OrderbookTestSigner::new();
    let expected = [
        (
            IrohaRuntimeProviderSlotV1::ProofOutcomeTransactionSigner,
            proof.expected_binding(),
        ),
        (
            IrohaRuntimeProviderSlotV1::RepairTransactionSigner,
            repair.expected_binding(),
        ),
        (
            IrohaRuntimeProviderSlotV1::ReserveTransactionSigner,
            reserve.expected_binding(),
        ),
        (
            IrohaRuntimeProviderSlotV1::OrderbookTransactionSigner,
            orderbook.expected_binding(),
        ),
    ];
    let mut config = default_runtime_config();
    let configured = &mut config.torii.sorafs_storage.native_transaction_signers;
    configured.proof_outcome = Some(actual_native_signer_binding(&expected[0].1));
    configured.repair = Some(actual_native_signer_binding(&expected[1].1));
    configured.reserve = Some(actual_native_signer_binding(&expected[2].1));
    configured.orderbook = Some(actual_native_signer_binding(&expected[3].1));

    let projected = IrohaRuntimeProviderBindingsV1::try_from_config(&config)
        .expect("project exact native signer bindings");

    for (slot, exact) in expected {
        let binding = projected
            .iter()
            .find(|binding| binding.slot() == slot)
            .expect("projected native signer role");
        assert_eq!(binding.handle(), exact.handle());
        assert_eq!(binding.revision(), Some(exact.qualification().revision()));
        assert_eq!(
            binding.policy_digest(),
            Some(exact.qualification().policy_digest())
        );
        assert_eq!(binding.native_signer_binding(), Some(&exact));
        assert_eq!(
            binding.native_signer_algorithm(),
            exact.public_key().try_algorithm().ok()
        );
    }
}

#[test]
fn native_signer_config_projection_rejects_algorithm_and_authority_substitution() {
    let provider = ProofOutcomeTestSigner::new();
    let exact = provider.expected_binding();
    let mut config = default_runtime_config();
    let mut substituted = actual_native_signer_binding(&exact);
    substituted.algorithm = iroha_crypto::Algorithm::Secp256k1;
    config
        .torii
        .sorafs_storage
        .native_transaction_signers
        .proof_outcome = Some(substituted);
    assert!(matches!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&config),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::ProofOutcomeTransactionSigner
        ))
    ));

    let other =
        iroha_crypto::KeyPair::try_from_seed(vec![0xA1; 32], iroha_crypto::Algorithm::Ed25519)
            .expect("derive substituted authority");
    let mut substituted = actual_native_signer_binding(&exact);
    substituted.authority = iroha_data_model::account::AccountId::new(other.public_key().clone());
    config
        .torii
        .sorafs_storage
        .native_transaction_signers
        .proof_outcome = Some(substituted);
    assert!(matches!(
        IrohaRuntimeProviderBindingsV1::try_from_config(&config),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::ProofOutcomeTransactionSigner
        ))
    ));
}

#[test]
fn native_signer_slot_rejects_role_confusion_in_public_binding() {
    let proof = ProofOutcomeTestSigner::new();
    assert!(matches!(
        IrohaRuntimeProviderBindingV1::try_new_native_signer(
            IrohaRuntimeProviderSlotV1::RepairTransactionSigner,
            proof.expected_binding(),
        ),
        Err(IrohaRuntimeProviderRegistryErrorV1::InvalidBinding(
            IrohaRuntimeProviderSlotV1::RepairTransactionSigner
        ))
    ));
}

#[test]
fn registry_qualifies_all_four_native_signers_before_forwarding() {
    let proof = Arc::new(ProofOutcomeTestSigner::new());
    let repair = Arc::new(RepairTestSigner::new());
    let reserve = Arc::new(ReserveTestSigner::new());
    let orderbook = Arc::new(OrderbookTestSigner::new());
    let expected = [
        (
            IrohaRuntimeProviderSlotV1::ProofOutcomeTransactionSigner,
            proof.expected_binding(),
        ),
        (
            IrohaRuntimeProviderSlotV1::RepairTransactionSigner,
            repair.expected_binding(),
        ),
        (
            IrohaRuntimeProviderSlotV1::ReserveTransactionSigner,
            reserve.expected_binding(),
        ),
        (
            IrohaRuntimeProviderSlotV1::OrderbookTransactionSigner,
            orderbook.expected_binding(),
        ),
    ];
    let bindings = native_signer_catalog(expected.clone());
    let registry = FixedRegistry(
        IrohaRuntimeDeps::default()
            .with_sorafs_proof_outcome_signer(proof)
            .with_sorafs_repair_transaction_signer(repair)
            .with_sorafs_reserve_transaction_signer(reserve)
            .with_sorafs_orderbook_transaction_signer(orderbook),
    );

    let resolved = resolve_runtime_deps_from_bindings(&bindings, Some(&registry))
        .expect("qualify all native signers");
    let observed = [
        observed_native_signer_binding(
            resolved
                .sorafs_proof_outcome_signer
                .as_ref()
                .expect("qualified proof signer")
                .as_ref(),
        ),
        observed_native_signer_binding(
            resolved
                .sorafs_repair_transaction_signer
                .as_ref()
                .expect("qualified repair signer")
                .as_ref(),
        ),
        observed_native_signer_binding(
            resolved
                .sorafs_reserve_transaction_signer
                .as_ref()
                .expect("qualified reserve signer")
                .as_ref(),
        ),
        observed_native_signer_binding(
            resolved
                .sorafs_orderbook_transaction_signer
                .as_ref()
                .expect("qualified orderbook signer")
                .as_ref(),
        ),
    ];
    assert_eq!(
        observed,
        expected.map(|(_, binding)| binding),
        "qualified facades must expose only their immutable config bindings"
    );
}

#[test]
fn registry_rejects_missing_role_confused_substituted_and_stale_native_signers() {
    let good = Arc::new(ProofOutcomeTestSigner::new());
    let exact = good.expected_binding();
    let exact_catalog = native_signer_catalog([(
        IrohaRuntimeProviderSlotV1::ProofOutcomeTransactionSigner,
        exact.clone(),
    )]);
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&exact_catalog, Some(&EmptyRegistry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::IncompleteResolution)
    ));

    let confused = Arc::new(RoleConfusedProofOutcomeSigner(ProofOutcomeTestSigner::new()));
    let confused_registry =
        FixedRegistry(IrohaRuntimeDeps::default().with_sorafs_proof_outcome_signer(confused));
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&exact_catalog, Some(&confused_registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let substituted = iroha_torii::SorafsNativeTransactionSignerBindingV1::try_new(
        iroha_torii::SorafsNativeTransactionSignerRoleV1::ProofOutcome,
        "hsm://registry/proof-outcome/secondary",
        exact.authority().clone(),
        exact.public_key().clone(),
        exact.qualification(),
    )
    .expect("valid substituted config binding");
    let substituted_catalog = native_signer_catalog([(
        IrohaRuntimeProviderSlotV1::ProofOutcomeTransactionSigner,
        substituted,
    )]);
    let good_registry =
        FixedRegistry(IrohaRuntimeDeps::default().with_sorafs_proof_outcome_signer(good.clone()));
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&substituted_catalog, Some(&good_registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::BindingMismatch)
    ));

    let stale = iroha_torii::SorafsNativeTransactionSignerBindingV1::try_new(
        iroha_torii::SorafsNativeTransactionSignerRoleV1::ProofOutcome,
        exact.handle(),
        exact.authority().clone(),
        exact.public_key().clone(),
        iroha_torii::SorafsNativeTransactionSignerQualificationV1::new(
            exact.qualification().revision() + 1,
            exact.qualification().policy_digest(),
        ),
    )
    .expect("valid stale config binding");
    let stale_catalog = native_signer_catalog([(
        IrohaRuntimeProviderSlotV1::ProofOutcomeTransactionSigner,
        stale,
    )]);
    let good_registry =
        FixedRegistry(IrohaRuntimeDeps::default().with_sorafs_proof_outcome_signer(good));
    assert!(matches!(
        resolve_runtime_deps_from_bindings(&stale_catalog, Some(&good_registry)),
        Err(IrohaRuntimeProviderRegistryErrorV1::StaleOrRevoked)
    ));
}

#[test]
fn unrequested_native_signers_are_rejected_individually() {
    let proof_provider = Arc::new(ProofOutcomeTestSigner::new());
    let proof_binding = proof_provider.expected_binding();
    let proof_signer = iroha_torii::qualify_sorafs_proof_outcome_transaction_signer_v1(
        proof_binding,
        proof_provider,
    )
    .expect("qualify proof-outcome test signer");
    let repair_provider = Arc::new(RepairTestSigner::new());
    let repair_binding = repair_provider.expected_binding();
    let repair_signer =
        iroha_torii::qualify_sorafs_repair_transaction_signer_v1(repair_binding, repair_provider)
            .expect("qualify repair test signer");
    let reserve_provider = Arc::new(ReserveTestSigner::new());
    let reserve_binding = reserve_provider.expected_binding();
    let reserve_signer = iroha_torii::qualify_sorafs_reserve_transaction_signer_v1(
        reserve_binding,
        reserve_provider,
    )
    .expect("qualify reserve test signer");
    let orderbook_provider = Arc::new(OrderbookTestSigner::new());
    let orderbook_binding = orderbook_provider.expected_binding();
    let orderbook_signer = iroha_torii::qualify_sorafs_orderbook_transaction_signer_v1(
        orderbook_binding,
        orderbook_provider,
    )
    .expect("qualify orderbook test signer");
    let unrequested_dependencies = [
        IrohaRuntimeDeps::default().with_sorafs_proof_outcome_signer(proof_signer),
        IrohaRuntimeDeps::default().with_sorafs_repair_transaction_signer(repair_signer),
        IrohaRuntimeDeps::default().with_sorafs_reserve_transaction_signer(reserve_signer),
        IrohaRuntimeDeps::default().with_sorafs_orderbook_transaction_signer(orderbook_signer),
    ];
    let empty_bindings = IrohaRuntimeProviderBindingsV1 {
        chain_id: "production-chain".to_owned(),
        bindings: Vec::new(),
    };

    for dependencies in unrequested_dependencies {
        let registry = FixedRegistry(dependencies);
        assert!(matches!(
            resolve_runtime_deps_from_bindings(&empty_bindings, Some(&registry)),
            Err(IrohaRuntimeProviderRegistryErrorV1::UnexpectedProviders)
        ));
    }
}
