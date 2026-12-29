#[test]
fn installing_manifests_populates_privacy_registry() {
    use iroha_crypto::privacy::{LaneCommitmentId, LanePrivacyCommitment, MerkleCommitment};

    let (_time_handle, _time_source, queue) = queue_fixture(Duration::default());

    let mut statuses = BTreeMap::new();
    statuses.insert(
        LaneId::SINGLE,
        LaneManifestStatus {
            lane: LaneId::SINGLE,
            alias: "default".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::CommitmentOnly,
            governance: None,
            manifest_path: Some(PathBuf::from("/tmp/privacy.json")),
            governance_rules: None,
            privacy_commitments: vec![LanePrivacyCommitment::merkle(
                LaneCommitmentId::new(7),
                MerkleCommitment::from_root_bytes([0x11; 32], 4),
            )],
        },
    );
    let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
    queue.install_lane_manifests(&manifests);

    let registry = queue.lane_privacy_registry();
    assert!(
        registry
            .lane(LaneId::SINGLE)
            .expect("lane registry entry")
            .get(LaneCommitmentId::new(7))
            .is_some()
    );
}

#[tokio::test]
async fn governance_manifest_allows_multisig_propose_envelope_from_live_signer() {
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let signer_key = checked_random_queue_keypair();
    let signer_id = AccountId::new(signer_key.public_key().clone());
    let cosigner_key = checked_random_queue_keypair();
    let cosigner_id = AccountId::new(cosigner_key.public_key().clone());
    let validator_key = checked_random_queue_keypair();
    let validator_id = AccountId::new(validator_key.public_key().clone());
    let multisig_key = checked_random_queue_keypair();
    let multisig_id = AccountId::new(multisig_key.public_key().clone());
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("static domain");

    let mut multisig_metadata = Metadata::default();
    multisig_metadata.insert(
        crate::smartcontracts::isi::multisig::spec_key(),
        Json::new(MultisigSpec {
            signatories: BTreeMap::from([(signer_id.clone(), 1), (cosigner_id.clone(), 1)]),
            quorum: nonzero!(2_u16),
            transaction_ttl_ms: nonzero!(
                iroha_executor_data_model::isi::multisig::DEFAULT_MULTISIG_TTL_MS
            ),
        }),
    );

    let domain = Domain::new(domain_id.clone()).build(&signer_id);
    let signer = Account::new(signer_id.clone()).build(&signer_id);
    let cosigner = Account::new(cosigner_id.clone()).build(&cosigner_id);
    let validator = Account::new(validator_id.clone()).build(&validator_id);
    let multisig = Account::new(multisig_id.clone())
        .with_metadata(multisig_metadata)
        .build(&multisig_id);
    let world = World::with([domain], [signer, cosigner, validator, multisig], []);
    let mut state = State::new(world, kura, query_handle);
    {
        let nexus = state.nexus.get_mut();
        nexus.enabled = true;
        zero_nexus_fees(nexus);
        nexus.lane_config =
            iroha_config::parameters::actual::LaneConfig::from_catalog(&nexus.lane_catalog);
    }
    let state = Arc::new(state);

    let queue = Arc::new(Queue::test(config_factory(), &time_source));
    let rules = GovernanceRules {
        validators: vec![validator_id.clone()],
        quorum: Some(3),
        ..GovernanceRules::default()
    };
    let status = full_replica_manifest_status(
        "centralbank",
        Some("parliament"),
        "/tmp/manifest.json",
        rules,
    );
    let manifests = single_lane_manifest_registry(status);
    queue.reconfigure_nexus_with_state(&state.nexus_snapshot(), &state, None);
    queue.install_lane_manifests(&manifests);

    let tx = accepted_tx_with(
        signer_id,
        &signer_key,
        &time_source,
        vec![InstructionBox::from(MultisigPropose::new(
            multisig_id,
            vec![InstructionBox::from(Log::new(
                Level::INFO,
                "multisig envelope".into(),
            ))],
            None,
        ))],
        Metadata::default(),
    );
    queue
        .push(tx, state.view())
        .expect("multisig propose envelopes from live signers should bypass lane-validator gating");
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn lane_compliance_policy_blocks_transactions() {
    let fixture = shared_queue_test_state();
    let state = fixture.state;
    let (_time_handle, time_source) = TimeSource::new_mock(Duration::default());

    let (allowed_id, allowed_keypair) = gen_account_in("wonderland");
    let (denied_id, denied_keypair) = gen_account_in("wonderland");
    let (confidential_id, confidential_keypair) = gen_account_in("wonderland");

    // Build a Merkle commitment + witness for privacy-gated policies
    let first_leaf = [0x01_u8; 32];
    let proof = MerkleProof::from_audit_path_bytes(0, vec![[0x02_u8; 32]]);
    let merkle_root = MerkleWitness::new(first_leaf, proof.clone())
        .implied_root(8)
        .expect("valid lane proof must produce a root");
    let merkle_commitment = LanePrivacyCommitment::merkle(
        LaneCommitmentId::new(9),
        MerkleCommitment::new(merkle_root, 8),
    );

    let queue_inner = Queue::test(config_factory(), &time_source);
    let policy = LaneCompliancePolicy {
        id: LaneCompliancePolicyId::new(Hash::prehashed([0xAA; 32])),
        version: 1,
        lane_id: LaneId::SINGLE,
        dataspace_id: DataSpaceId::UNIVERSAL,
        jurisdiction: JurisdictionSet::default(),
        deny: vec![LaneComplianceRule {
            selector: ParticipantSelector {
                account: Some(denied_id.clone()),
                ..ParticipantSelector::default()
            },
            reason_code: Some("denied account".to_string()),
            jurisdiction_override: JurisdictionSet::default(),
        }],
        allow: vec![
            LaneComplianceRule {
                selector: ParticipantSelector {
                    account: Some(allowed_id.clone()),
                    ..ParticipantSelector::default()
                },
                reason_code: Some("allowed account".to_string()),
                jurisdiction_override: JurisdictionSet::default(),
            },
            LaneComplianceRule {
                selector: ParticipantSelector {
                    account: Some(confidential_id.clone()),
                    privacy_commitments_any_of: vec![LaneCommitmentId::new(9)],
                    ..ParticipantSelector::default()
                },
                reason_code: Some("confidential allowed".to_string()),
                jurisdiction_override: JurisdictionSet::default(),
            },
        ],
        transfer_limits: Vec::new(),
        audit_controls: AuditControls::default(),
        metadata: Metadata::default(),
    };
    let engine = LaneComplianceEngine::from_policies(vec![policy], false).expect("engine");
    *queue_inner.lane_compliance.write() = Some(Arc::new(engine));
    let queue = Arc::new(queue_inner);
    let mut statuses = BTreeMap::new();
    statuses.insert(
        LaneId::SINGLE,
        LaneManifestStatus {
            lane: LaneId::SINGLE,
            alias: "confidential".to_string(),
            dataspace: DataSpaceId::UNIVERSAL,
            visibility: LaneVisibility::Public,
            storage: LaneStorageProfile::CommitmentOnly,
            governance: None,
            manifest_path: Some(PathBuf::from("/tmp/privacy.json")),
            governance_rules: None,
            privacy_commitments: vec![merkle_commitment],
        },
    );
    let manifests = Arc::new(LaneManifestRegistry::from_statuses(statuses));
    queue.install_lane_manifests(&manifests);

    let denied_tx = accepted_tx_by(denied_id.clone(), &denied_keypair, &time_source);
    let err = queue
        .push(denied_tx, state.view())
        .expect_err("denied account should be rejected");
    assert!(matches!(err.err, Error::LaneComplianceDenied { .. }));

    let allowed_tx = accepted_tx_by(allowed_id.clone(), &allowed_keypair, &time_source);
    queue
        .push(allowed_tx, state.view())
        .expect("allowed account should pass");

    // Confidential account is denied without a privacy witness.
    let confidential_tx =
        accepted_tx_by(confidential_id.clone(), &confidential_keypair, &time_source);
    let err = queue
        .push(confidential_tx, state.view())
        .expect_err("missing privacy proof should be rejected");
    assert!(matches!(
        err.err,
        Error::LanePrivacyProofRejected { .. } | Error::LaneComplianceDenied { .. }
    ));

    // Attach a valid privacy proof to satisfy the policy.
    let proof_attachment = ProofAttachment {
        backend: Ident::from_str("halo2/ipa").expect("ident"),
        proof: ProofBox {
            backend: Ident::from_str("halo2/ipa").expect("ident"),
            bytes: vec![0xAA],
        },
        vk_ref: iroha_data_model::proof::VerifyingKeyId::new("halo2/ipa", "privacy"),
        vk_commitment: None,
        envelope_hash: None,
        lane_privacy: Some(LanePrivacyProof {
            commitment_id: LaneCommitmentId::new(9),
            witness: LanePrivacyWitness::Merkle(LanePrivacyMerkleWitness {
                leaf: first_leaf,
                proof,
            }),
        }),
    };
    let attachments = ProofAttachmentList::try_from(vec![proof_attachment])
        .expect("one attachment is a valid bounded proof list");
    let confidential_tx = accepted_tx_with_attachments(
        confidential_id,
        &confidential_keypair,
        &time_source,
        vec![sample_unregister_instruction()],
        Metadata::default(),
        Some(attachments),
    );
    queue
        .push(confidential_tx, state.view())
        .expect("privacy proof should satisfy lane policy");
}

#[tokio::test]
async fn governance_manifest_enforces_quorum_metadata() {
    let fixture = shared_queue_test_state();
    let state = fixture.state;
    #[cfg(feature = "telemetry")]
    let metrics = fixture.metrics;
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());

    let (validator_primary, primary_keypair) = gen_account_in("wonderland");
    let (validator_secondary, _secondary_keypair) = gen_account_in("wonderland");
    let mut protected = BTreeSet::new();
    protected.insert(Name::from_str("apps").expect("static namespace"));
    let rules = GovernanceRules {
        validators: vec![validator_primary.clone(), validator_secondary.clone()],
        quorum: Some(2),
        protected_namespaces: protected,
        ..GovernanceRules::default()
    };
    install_governed_manifest(&queue, "gov", rules);

    let (contract_address, activate) = test_contract_activation(&validator_primary);

    // Without additional approvals the quorum rule must reject the transaction.
    let metadata = governance_contract_metadata(&contract_address);
    let tx = accepted_tx_with(
        validator_primary.clone(),
        &primary_keypair,
        &time_source,
        vec![activate.clone()],
        metadata,
    );
    let err = queue
        .push(tx, state.view())
        .expect_err("quorum without approvals should reject");
    assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_quorum_total(&metrics, "rejected", 1);
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_admission_total(&metrics, "quorum_rejected", 1);

    // Duplicate metadata approvals are malformed even when the unique approver set
    // would satisfy quorum.
    let mut metadata = governance_contract_metadata(&contract_address);
    metadata.insert(
        (*super::GOV_APPROVERS_METADATA_KEY).clone(),
        Json::new(vec![
            validator_secondary.to_string(),
            validator_secondary.to_string(),
        ]),
    );
    let tx = accepted_tx_with(
        validator_primary.clone(),
        &primary_keypair,
        &time_source,
        vec![activate.clone()],
        metadata,
    );
    let err = queue
        .push(tx, state.view())
        .expect_err("duplicate manifest approvers should reject");
    match err.err {
        Error::GovernanceNotPermitted { reason, .. } => {
            assert!(
                reason.contains("duplicate approvers"),
                "expected duplicate approver rejection, got {reason}"
            );
        }
        other => panic!("expected governance rejection, got {other:?}"),
    }

    // Attach metadata listing the secondary validator so the quorum threshold is satisfied.
    let mut metadata = governance_contract_metadata(&contract_address);
    metadata.insert(
        (*super::GOV_APPROVERS_METADATA_KEY).clone(),
        Json::new(vec![validator_secondary.to_string()]),
    );
    let tx = accepted_tx_with(
        validator_primary.clone(),
        &primary_keypair,
        &time_source,
        vec![activate],
        metadata,
    );
    queue
        .push(tx, state.view())
        .expect("quorum satisfied via metadata approvals");
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_quorum_total(&metrics, "satisfied", 1);
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_admission_total(&metrics, "allowed", 1);
}

#[tokio::test]
async fn governance_manifest_rejects_non_validator_authority_for_protected_contract_ops() {
    let fixture = shared_queue_test_state();
    let state = fixture.state;
    #[cfg(feature = "telemetry")]
    let metrics = fixture.metrics;
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());

    let (validator_id, _validator_keypair) = gen_account_in("wonderland");
    let (other_id, other_keypair) = gen_account_in("wonderland");
    let rules = protected_namespace_rules(vec![validator_id.clone()]);
    install_governed_manifest(&queue, "gov", rules);

    let (contract_address, activate) = test_contract_activation(&validator_id);
    let metadata = governance_contract_metadata(&contract_address);

    let tx = accepted_tx_with(
        other_id.clone(),
        &other_keypair,
        &time_source,
        vec![activate],
        metadata,
    );
    let err = queue
        .push(tx, state.view())
        .expect_err("protected contract operations must still require validator authority");
    assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_admission_total(&metrics, "non_validator_authority", 1);
}

#[tokio::test]
async fn governance_manifest_rejects_duplicate_validator_set_for_protected_contract_ops() {
    let fixture = shared_queue_test_state();
    let state = fixture.state;
    #[cfg(feature = "telemetry")]
    let metrics = fixture.metrics;
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());

    let (validator_id, validator_keypair) = gen_account_in("wonderland");
    let rules = protected_namespace_rules(vec![validator_id.clone(), validator_id.clone()]);
    install_governed_manifest(&queue, "gov", rules);

    let (contract_address, activate) = test_contract_activation(&validator_id);
    let metadata = governance_contract_metadata(&contract_address);

    let tx = accepted_tx_with(
        validator_id,
        &validator_keypair,
        &time_source,
        vec![activate],
        metadata,
    );
    let err = queue
        .push(tx, state.view())
        .expect_err("duplicate manifest validators must fail closed");
    match err.err {
        Error::GovernanceNotPermitted { reason, .. } => {
            assert!(
                reason.contains("duplicate validators"),
                "expected duplicate validator rejection, got {reason}"
            );
        }
        other => panic!("expected governance rejection, got {other:?}"),
    }
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_admission_total(&metrics, "malformed_validators", 1);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn governance_manifest_enforces_protected_namespace_metadata() {
    let fixture = shared_queue_test_state();
    let state = fixture.state;
    #[cfg(feature = "telemetry")]
    let metrics = fixture.metrics;
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());

    let (validator, keypair) = gen_account_in("wonderland");

    let rules = protected_namespace_rules(vec![validator.clone()]);
    install_governed_manifest(&queue, "gov", rules);

    let (contract_address, activate) = test_contract_activation(&validator);
    let other_contract_address = test_contract_address(&validator, 1);

    // Metadata with a governed contract address is accepted for protected contract ops.
    let metadata = governance_contract_metadata(&contract_address);
    let tx = accepted_tx_with(
        validator.clone(),
        &keypair,
        &time_source,
        vec![activate.clone()],
        metadata,
    );
    queue
        .push(tx, state.view())
        .expect("governed contract metadata should be accepted");
    #[cfg(feature = "telemetry")]
    assert_eq!(
        metrics
            .governance_protected_namespace_total
            .with_label_values(&["allowed"])
            .get(),
        1
    );
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_admission_total(&metrics, "protected_namespace_rejected", 0);

    // Missing governance contract address metadata must be rejected.
    let metadata_missing_cid = Metadata::default();
    let tx = accepted_tx_with(
        validator.clone(),
        &keypair,
        &time_source,
        vec![activate.clone()],
        metadata_missing_cid,
    );
    let err = queue
        .push(tx, state.view())
        .expect_err("missing contract id metadata must reject");
    assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
    #[cfg(feature = "telemetry")]
    assert_eq!(
        metrics
            .governance_protected_namespace_total
            .with_label_values(&["rejected"])
            .get(),
        1
    );
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_admission_total(&metrics, "protected_namespace_rejected", 1);

    // Mismatched contract-address hints must be rejected.
    let mut valid_metadata = governance_contract_metadata(&contract_address);
    valid_metadata.insert(
        (*super::CONTRACT_ADDRESS_METADATA_KEY).clone(),
        Json::new(other_contract_address.to_string()),
    );
    let tx = accepted_tx_with(
        validator.clone(),
        &keypair,
        &time_source,
        vec![activate],
        valid_metadata,
    );
    let err = queue
        .push(tx, state.view())
        .expect_err("mismatched contract-address metadata must reject");
    assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
    #[cfg(feature = "telemetry")]
    assert_eq!(
        metrics
            .governance_protected_namespace_total
            .with_label_values(&["allowed"])
            .get(),
        1
    );
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_admission_total(&metrics, "allowed", 1);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn governance_manifest_requires_metadata_for_contract_namespace_ops() {
    let fixture = shared_queue_test_state();
    let state = fixture.state;
    #[cfg(feature = "telemetry")]
    let metrics = fixture.metrics;
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    let (validator, keypair) = gen_account_in("wonderland");

    let rules = protected_namespace_rules(vec![validator.clone()]);
    install_governed_manifest(&queue, "gov", rules);

    let (contract_address, activate) = test_contract_activation(&validator);
    let other_contract_address = test_contract_address(&validator, 1);

    // Missing metadata must reject when touching a protected namespace.
    let tx = accepted_tx_with(
        validator.clone(),
        &keypair,
        &time_source,
        vec![activate.clone()],
        Metadata::default(),
    );
    let err = queue
        .push(tx, state.view())
        .expect_err("protected namespace operations require governance metadata");
    assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
    #[cfg(feature = "telemetry")]
    assert_eq!(
        metrics
            .governance_protected_namespace_total
            .with_label_values(&["rejected"])
            .get(),
        1
    );

    // Metadata contract address present but mismatched should reject.
    let metadata_mismatch = governance_contract_metadata(&other_contract_address);
    let tx = accepted_tx_with(
        validator.clone(),
        &keypair,
        &time_source,
        vec![activate.clone()],
        metadata_mismatch,
    );
    let err = queue
        .push(tx, state.view())
        .expect_err("contract_id mismatch must reject");
    assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
    #[cfg(feature = "telemetry")]
    assert_eq!(
        metrics
            .governance_protected_namespace_total
            .with_label_values(&["rejected"])
            .get(),
        2
    );

    // Matching metadata should allow the transaction.
    let metadata_ok = governance_contract_metadata(&contract_address);
    let tx = accepted_tx_with(
        validator.clone(),
        &keypair,
        &time_source,
        vec![activate],
        metadata_ok,
    );
    queue
        .push(tx, state.view())
        .expect("matching metadata must allow");
    #[cfg(feature = "telemetry")]
    assert_eq!(
        metrics
            .governance_protected_namespace_total
            .with_label_values(&["allowed"])
            .get(),
        1
    );

    // Contract artifact instructions must also carry governance metadata.
    let (code_hash, code) = minimal_contract_bytes();
    let total_size = u64::try_from(code.len()).expect("contract fixture size fits u64");
    let artifact_operations = [
        (
            "register bytes",
            InstructionBox::from(RegisterSmartContractBytes {
                code_hash,
                code: code.clone(),
            }),
        ),
        (
            "upload chunk",
            InstructionBox::from(UploadSmartContractCodeChunk {
                code_hash,
                total_size,
                chunk_index: 0,
                chunk_count: 1,
                chunk: code,
            }),
        ),
        (
            "finalize upload",
            InstructionBox::from(FinalizeSmartContractCodeUpload {
                code_hash,
                total_size,
                chunk_count: 1,
            }),
        ),
    ];

    for (label, operation) in artifact_operations {
        let tx = accepted_tx_with(
            validator.clone(),
            &keypair,
            &time_source,
            vec![operation.clone()],
            Metadata::default(),
        );
        let err = queue
            .push(tx, state.view())
            .expect_err("contract artifact operation requires governance metadata");
        assert!(
            matches!(err.err, Error::GovernanceNotPermitted { .. }),
            "unexpected {label} admission result: {err:?}"
        );

        let metadata = governance_contract_metadata(&contract_address);
        let tx = accepted_tx_with(
            validator.clone(),
            &keypair,
            &time_source,
            vec![operation],
            metadata,
        );
        queue
            .push(tx, state.view())
            .unwrap_or_else(|error| panic!("{label} metadata should be satisfied: {error:?}"));
    }

    let cancel = InstructionBox::from(
        iroha_data_model::isi::smart_contract_code::CancelSmartContractCodeUpload { code_hash },
    );
    let tx = accepted_tx_with(
        validator,
        &keypair,
        &time_source,
        vec![cancel],
        Metadata::default(),
    );
    queue
        .push(tx, state.view())
        .expect("owner cleanup must not require deployment governance metadata");
}

#[tokio::test]
async fn governance_manifest_rejects_cross_namespace_rebind() {
    let kura = Kura::blank_kura_for_testing();
    let query_handle = LiveQueryStore::start_test();
    let mut world = world_with_test_domains();
    let (validator, keypair) = gen_account_in("wonderland");
    let existing_contract_address = test_contract_address(&validator, 7);
    world
        .contract_instances
        .insert(existing_contract_address.clone(), Hash::new(b"demo"));
    let state = Arc::new(State::new(world, kura.clone(), query_handle.clone()));
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());

    let mut protected = BTreeSet::new();
    protected.insert(Name::from_str("apps").expect("static namespace"));
    protected.insert(Name::from_str("ops").expect("static namespace"));
    let rules = GovernanceRules {
        validators: vec![validator.clone()],
        protected_namespaces: protected,
        ..GovernanceRules::default()
    };
    install_governed_manifest(&queue, "gov", rules);

    let code_hash = iroha_crypto::Hash::new(b"demo");
    let instruction_contract_address = test_contract_address(&validator, 8);
    let activate = InstructionBox::from(ActivateContractInstance {
        contract_address: instruction_contract_address,
        code_hash,
    });

    let metadata = governance_contract_metadata(&existing_contract_address);

    let tx = accepted_tx_with(
        validator.clone(),
        &keypair,
        &time_source,
        vec![activate],
        metadata,
    );
    let err = queue
        .push(tx, state.view())
        .expect_err("cross-namespace rebinding must be rejected");
    assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
}

#[tokio::test]
async fn governance_manifest_runtime_upgrade_hook_blocks_when_disabled() {
    let fixture = shared_queue_test_state();
    let state = fixture.state;
    #[cfg(feature = "telemetry")]
    let metrics = fixture.metrics;
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    let (validator, keypair) = gen_account_in("wonderland");
    let rules = GovernanceRules {
        hooks: GovernanceHooks {
            runtime_upgrade: Some(RuntimeUpgradeHook {
                allow: false,
                require_metadata: false,
                metadata_key: None,
                allowed_ids: None,
            }),
            ..GovernanceHooks::default()
        },
        ..GovernanceRules::default()
    };
    install_governed_manifest(&queue, "upgrade", rules);

    let tx = accepted_tx_with(
        validator.clone(),
        &keypair,
        &time_source,
        vec![runtime_upgrade_instruction()],
        Metadata::default(),
    );
    let err = queue
        .push(tx, state.view())
        .expect_err("runtime upgrade instructions must be rejected when hook is disabled");
    assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_hook_total(&metrics, "runtime_upgrade", "rejected", 1);
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_admission_total(&metrics, "runtime_hook_rejected", 1);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn governance_manifest_runtime_upgrade_hook_requires_metadata() {
    let fixture = shared_queue_test_state();
    let state = fixture.state;
    #[cfg(feature = "telemetry")]
    let metrics = fixture.metrics;
    let (_time_handle, time_source, queue) = shared_queue_fixture(Duration::default());
    let (validator, keypair) = gen_account_in("wonderland");
    let metadata_key = Name::from_str("gov_upgrade_id").expect("static metadata key");
    let mut allowed_ids = BTreeSet::new();
    allowed_ids.insert(RUNTIME_UPGRADE_ALLOWED_ID.to_string());
    let rules = GovernanceRules {
        hooks: GovernanceHooks {
            runtime_upgrade: Some(RuntimeUpgradeHook {
                allow: true,
                require_metadata: true,
                metadata_key: Some(metadata_key.clone()),
                allowed_ids: Some(allowed_ids),
            }),
            ..GovernanceHooks::default()
        },
        ..GovernanceRules::default()
    };
    install_governed_manifest(&queue, "upgrade", rules);

    let tx_missing_metadata = accepted_tx_with(
        validator.clone(),
        &keypair,
        &time_source,
        vec![runtime_upgrade_instruction()],
        Metadata::default(),
    );
    let err = queue
        .push(tx_missing_metadata, state.view())
        .expect_err("hook requires metadata and should reject when absent");
    assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_hook_total(&metrics, "runtime_upgrade", "rejected", 1);
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_admission_total(&metrics, "runtime_hook_rejected", 1);

    let mut wrong_metadata = Metadata::default();
    wrong_metadata.insert(metadata_key.clone(), Json::new("not-allowed"));
    let tx_wrong = accepted_tx_with(
        validator.clone(),
        &keypair,
        &time_source,
        vec![runtime_upgrade_instruction()],
        wrong_metadata,
    );
    let err = queue
        .push(tx_wrong, state.view())
        .expect_err("hook must reject metadata values outside allowlist");
    assert!(matches!(err.err, Error::GovernanceNotPermitted { .. }));
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_hook_total(&metrics, "runtime_upgrade", "rejected", 2);
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_admission_total(&metrics, "runtime_hook_rejected", 2);

    let mut valid_metadata = Metadata::default();
    valid_metadata.insert(metadata_key.clone(), Json::new(RUNTIME_UPGRADE_ALLOWED_ID));
    let tx_valid = accepted_tx_with(
        validator.clone(),
        &keypair,
        &time_source,
        vec![runtime_upgrade_instruction()],
        valid_metadata,
    );
    queue
        .push(tx_valid, state.view())
        .expect("hook should allow runtime upgrade with approved metadata");
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_hook_total(&metrics, "runtime_upgrade", "allowed", 1);
    #[cfg(feature = "telemetry")]
    assert_governance_manifest_admission_total(&metrics, "allowed", 1);
}

fn accepted_tx_by_someone(time_source: &TimeSource) -> AcceptedTransaction<'static> {
    let (account_id, key_pair) = gen_account_in("wonderland");
    accepted_tx_by(account_id, &key_pair, time_source)
}

fn register_accepted_tx_authority_for_queue_test(
    state: &mut State,
    transaction: &AcceptedTransaction<'_>,
) {
    register_test_authority(state, transaction.as_ref().authority());
}

fn accepted_unique_entrypoint_tx_by_someone(
    time_source: &TimeSource,
) -> AcceptedTransaction<'static> {
    let (account_id, key_pair) = gen_account_in("wonderland");
    let domain_name = unique_test_domain_name("reservation");
    let instructions = vec![InstructionBox::from(Unregister::domain(
        DomainId::try_new(&domain_name, "universal").expect("unique reservation domain"),
    ))];
    accepted_tx_with(
        account_id,
        &key_pair,
        time_source,
        instructions,
        Metadata::default(),
    )
}

#[cfg(feature = "telemetry")]
fn accepted_tx_in_dataspace_by_someone(
    dataspace_alias: &str,
    time_source: &TimeSource,
) -> AcceptedTransaction<'static> {
    let (account_id, key_pair) = gen_account_in("wonderland");
    let domain_name = unique_test_domain_name("dummy");
    let instructions = vec![InstructionBox::from(Unregister::domain(
        DomainId::try_new(&domain_name, dataspace_alias).unwrap(),
    ))];
    accepted_tx_with(
        account_id,
        &key_pair,
        time_source,
        instructions,
        Metadata::default(),
    )
}
