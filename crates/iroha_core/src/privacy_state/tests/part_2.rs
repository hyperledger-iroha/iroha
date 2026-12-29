#[test]
fn pgc_retention_rollover_keeps_exact_parent_linked_windows() {
    for retained in [1_u32, 2, 3] {
        let mut fixture = pgc_persisted_fixture();
        for _ in 0..retained + 2 {
            fixture.advance_with_retention(retained);
        }
        let snapshot = fixture
            .load_with_retention(retained)
            .expect("small retained window");
        assert_eq!(
            fixture.roots.view().iter().count(),
            usize::try_from(retained).expect("small retention")
        );
        assert_eq!(snapshot.current_epoch(), u64::from(retained) + 3);
        assert!(snapshot.retention_anchor().is_some());
        assert_eq!(
            snapshot.retained_current_root(),
            Some((snapshot.current_epoch(), snapshot.current_root()))
        );
    }

    let retained = PrivacyConsensusLimitsV1::taira_default().retained_root_count;
    let mut fixture = pgc_persisted_fixture();
    for _ in 1..retained {
        fixture.advance_with_retention(retained);
    }
    assert_eq!(
        fixture.roots.view().iter().count(),
        usize::try_from(retained).expect("Taira retention")
    );
    assert!(
        fixture
            .root_heads
            .view()
            .get(&fixture.head_key)
            .expect("pre-rollover head")
            .retention_anchor()
            .is_none(),
        "epoch 2048 still retains the canonical bootstrap"
    );

    fixture.advance_with_retention(retained);
    let snapshot = fixture
        .load_with_retention(retained)
        .expect("2048-to-2049 rollover");
    assert_eq!(snapshot.current_epoch(), u64::from(retained) + 1);
    let anchor = snapshot
        .retention_anchor()
        .expect("rollover anchor replaces pruned bootstrap");
    assert_eq!(anchor.epoch(), PRIVACY_PGC_BOOTSTRAP_INITIAL_EPOCH_V1);
    assert_eq!(anchor.root(), fixture.invariant().bootstrap_root());
    assert_eq!(
        fixture.roots.view().iter().count(),
        usize::try_from(retained).expect("Taira retention")
    );
    fixture
        .validate()
        .expect("default-policy persisted state survives exact rollover");
}

#[test]
fn pgc_retention_lowering_is_immediate_atomic_and_restart_safe() {
    let mut fixture = pgc_persisted_fixture();
    for _ in 0..5 {
        fixture.advance_with_retention(6);
    }
    assert_eq!(fixture.roots.view().iter().count(), 6);

    let roots_before = root_entries(&fixture.roots);
    assert!(matches!(
        plan_privacy_root_retention_reduction_v1(
            &fixture.roots.view(),
            PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1,
            0,
        ),
        Err(PrivacyRootHistoryErrorV1::ZeroRetention)
    ));
    assert_eq!(
        root_entries(&fixture.roots),
        roots_before,
        "invalid lowering plan must be read-only"
    );

    fixture.tighten_retention(3);
    let snapshot = fixture
        .load_with_retention(3)
        .expect("lowered retained window");
    assert_eq!(fixture.roots.view().iter().count(), 3);
    assert_eq!(snapshot.current_epoch(), 6);
    assert_eq!(
        snapshot
            .retention_anchor()
            .expect("lowering anchor")
            .epoch(),
        3
    );

    let accounts = norito::json::to_json(&fixture.pgc_accounts).expect("encode accounts");
    let invariants =
        norito::json::to_json(&fixture.pgc_pool_invariants).expect("encode invariants");
    let roots = norito::json::to_json(&fixture.roots).expect("encode roots");
    let heads = norito::json::to_json(&fixture.root_heads).expect("encode heads");
    fixture.pgc_accounts = norito::json::from_json(&accounts).expect("restore accounts");
    fixture.pgc_pool_invariants = norito::json::from_json(&invariants).expect("restore invariants");
    fixture.roots = norito::json::from_json(&roots).expect("restore roots");
    fixture.root_heads = norito::json::from_json(&heads).expect("restore heads");
    fixture
        .load_with_retention(3)
        .expect("restart preserves lowered parent-linked window");
}

#[test]
fn pgc_retained_window_rejects_orphans_gaps_duplicates_reordering_and_forgery() {
    let rolled = || {
        let mut fixture = pgc_persisted_fixture();
        for _ in 0..4 {
            fixture.advance_with_retention(3);
        }
        fixture
            .load_with_retention(3)
            .expect("valid adversarial fixture");
        fixture
    };

    let mut fixture = rolled();
    let removed_key = root_entries(&fixture.roots)[1].0;
    remove_root(&mut fixture.roots, removed_key);
    assert!(
        fixture
            .load_with_retention(3)
            .expect_err("orphan in retained middle")
            .contains("gap or forged parent")
    );

    let mut fixture = rolled();
    let (first_key, first_provenance) = first_root_entry(&fixture.roots, "first retained root");
    let duplicate_key = PrivacyRootKeyV1::new(
        fixture.namespace,
        PrivacyRootRoleV1::PgcAccountState,
        first_key.epoch(),
        PrivacyRootV1::new(nonzero(0xE1)),
    )
    .expect("same-epoch alternate root");
    fixture.roots.insert(duplicate_key, first_provenance);
    assert!(
        fixture
            .load_with_retention(3)
            .expect_err("duplicate retained epoch")
            .contains("duplicate epoch")
    );

    let mut fixture = rolled();
    let retained = root_entries(&fixture.roots);
    fixture.roots.insert(retained[0].0, retained[1].1);
    fixture.roots.insert(retained[1].0, retained[0].1);
    assert!(
        fixture.load_with_retention(3).is_err(),
        "reordered provenance"
    );

    let mut fixture = rolled();
    let (first_key, first_provenance) = first_root_entry(&fixture.roots, "first retained root");
    let PrivacyRootProvenanceV1::VerifiedPgcSuccessor {
        statement_digest,
        admitted_at_height,
        action_index,
        parent_epoch,
        pool_invariant_digest,
        ..
    } = first_provenance
    else {
        panic!("rolled prefix starts with a PGC successor");
    };
    let forged_parent = PrivacyRootProvenanceV1::verified_pgc_successor(
        statement_digest,
        admitted_at_height,
        action_index,
        parent_epoch,
        PrivacyRootV1::new(nonzero(0xE2)),
        pool_invariant_digest,
    )
    .expect("locally valid forged parent");
    fixture.roots.insert(first_key, forged_parent);
    assert!(
        fixture
            .load_with_retention(3)
            .expect_err("forged pruned-prefix parent")
            .contains("exact pruned-prefix anchor")
    );

    for (anchor_epoch, anchor_root) in [
        (1, PrivacyRootV1::new(nonzero(0xE3))),
        (3, PrivacyRootV1::new(nonzero(0xE4))),
        (2, PrivacyRootV1::new(nonzero(0xE5))),
    ] {
        let mut fixture = rolled();
        let head = *fixture
            .root_heads
            .view()
            .get(&fixture.head_key)
            .expect("rolled head");
        fixture.root_heads.insert(
            fixture.head_key,
            PrivacyRootHeadRecordV1::new(
                head.epoch(),
                head.root(),
                head.provenance(),
                Some(
                    PrivacyRootRetentionAnchorV1::new(anchor_epoch, anchor_root)
                        .expect("locally valid forged anchor"),
                ),
            )
            .expect("locally valid forged head"),
        );
        assert!(
            fixture.load_with_retention(3).is_err(),
            "stale, advanced, and wrong-root anchors must reject"
        );
    }

    let mut fixture = pgc_persisted_fixture();
    let head = *fixture
        .root_heads
        .view()
        .get(&fixture.head_key)
        .expect("bootstrap head");
    fixture.root_heads.insert(
        fixture.head_key,
        PrivacyRootHeadRecordV1 {
            epoch: head.epoch(),
            root: head.root(),
            provenance: head.provenance(),
            retention_anchor: Some(
                PrivacyRootRetentionAnchorV1::new(1, fixture.root).expect("nonzero corrupt anchor"),
            ),
        },
    );
    assert!(
        fixture.load_with_retention(3).is_err(),
        "anchor with bootstrap"
    );

    let mut fixture = rolled();
    let altered = PrivacyPgcPoolInvariantV1::new(
        fixture.invariant().total_supply(),
        PrivacyRootV1::new(nonzero(0xE6)),
        fixture.bootstrap_digest,
        fixture.bootstrap_proof_digest,
    )
    .expect("altered immutable bootstrap root");
    fixture
        .pgc_pool_invariants
        .insert(fixture.invariant_key, altered);
    assert!(
        fixture
            .load_with_retention(3)
            .expect_err("mutated immutable metadata after rollover")
            .contains("different immutable pool invariant")
    );
}

#[test]
fn future_unanchored_retention_is_prevalidated_while_typed_histories_are_prunable() {
    let unanchored_namespace = PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::IrohaBootleLanternAnoncredV1,
        PrivacyNamespaceScopeV1::IssuerPolicy(
            iroha_data_model::privacy::PrivacyIssuerPolicyNamespaceV1 {
                issuer_id: PrivacyIssuerIdV1::new(nonzero(0xA6)),
                policy_id: PrivacyPolicyIdV1::new(nonzero(0xA7)),
            },
        ),
    );
    let provenance =
        PrivacyRootProvenanceV1::governance(PrivacyRootPublicationDigestV1::new(nonzero(0xA8)), 1)
            .expect("governance provenance");
    let mut non_pgc_roots = Storage::new();
    for epoch in 1..=2 {
        non_pgc_roots.insert(
            PrivacyRootKeyV1::new(
                unanchored_namespace,
                PrivacyRootRoleV1::Revocation,
                epoch,
                PrivacyRootV1::new([u8::try_from(epoch).expect("small epoch"); 32]),
            )
            .expect("FCMP++ root key"),
            provenance,
        );
    }
    validate_unanchored_privacy_root_retention_v1(&non_pgc_roots.view(), 2)
        .expect("inclusive future cap");
    assert!(
        validate_unanchored_privacy_root_retention_v1(&non_pgc_roots.view(), 1)
            .expect_err("unanchored histories cannot be implicitly pruned")
            .contains("exceeding scheduled retention 1")
    );
    assert!(validate_unanchored_privacy_root_retention_v1(&non_pgc_roots.view(), 0).is_err());

    for (namespace, role, label) in [
        (
            pgc_namespace(0xB7),
            PrivacyRootRoleV1::PgcAccountState,
            "PGC",
        ),
        (
            zk_ams_namespace(0xB8),
            PrivacyRootRoleV1::AccountRegistry,
            "ZK-AMS",
        ),
        (
            orchard_namespace(0xB9),
            PrivacyRootRoleV1::NoteCommitmentAnchor,
            "Orchard",
        ),
        (
            x509_ca_namespace(),
            PrivacyRootRoleV1::CertificateAuthorityMembership,
            "X.509 CA",
        ),
        (
            PrivacyNamespaceV1::new(
                PrivacyProtocolIdV1::MoneroFcmpPlusPlusV1,
                PrivacyNamespaceScopeV1::Pool(PrivacyPoolNamespaceV1 {
                    pool_id: PrivacyPoolIdV1::new(nonzero(0xBA)),
                }),
            ),
            PrivacyRootRoleV1::OutputSet,
            "FCMP++",
        ),
        (
            PrivacyNamespaceV1::new(
                PrivacyProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
                PrivacyNamespaceScopeV1::PoolProgram(
                    iroha_data_model::privacy::PrivacyPoolProgramNamespaceV1 {
                        pool_id: PrivacyPoolIdV1::new(nonzero(0xBB)),
                        program_id: iroha_data_model::privacy::PrivacyProgramIdV1::new(nonzero(
                            0xBC,
                        )),
                    },
                ),
            ),
            PrivacyRootRoleV1::ProgramState,
            "private-IVM",
        ),
        (
            PrivacyNamespaceV1::new(
                PrivacyProtocolIdV1::PqMaspStarkV0,
                PrivacyNamespaceScopeV1::Pool(PrivacyPoolNamespaceV1 {
                    pool_id: PrivacyPoolIdV1::new(nonzero(0xBD)),
                }),
            ),
            PrivacyRootRoleV1::NoteCommitmentAnchor,
            "PQ-MASP",
        ),
    ] {
        let mut roots = Storage::new();
        for epoch in 1..=3 {
            roots.insert(
                PrivacyRootKeyV1::new(
                    namespace,
                    role,
                    epoch,
                    PrivacyRootV1::new([u8::try_from(epoch).expect("small epoch"); 32]),
                )
                .expect("typed root key"),
                provenance,
            );
        }
        validate_unanchored_privacy_root_retention_v1(&roots.view(), 1)
            .unwrap_or_else(|error| panic!("{label} must use its typed pruning planner: {error}"));
    }
}

#[test]
fn persisted_state_rejects_orphan_privacy_items() {
    let activations = Storage::<PrivacyActivationKeyV1, PrivacyProtocolActivationRecordV1>::new();
    let pgc_accounts = Storage::<PrivacyPgcAccountKeyV1, PrivacyPgcAccountStateV1>::new();
    let pgc_pool_invariants =
        Storage::<PrivacyPgcPoolInvariantKeyV1, PrivacyPgcPoolInvariantV1>::new();
    let mut nullifiers = Storage::<PrivacyNullifierKeyV1, PrivacyStateItemRecordV1>::new();
    let commitments = Storage::<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>::new();
    let roots = Storage::<PrivacyRootKeyV1, PrivacyRootProvenanceV1>::new();
    let root_heads = Storage::<PrivacyRootHeadKeyV1, PrivacyRootHeadRecordV1>::new();
    nullifiers.insert(
        PrivacyNullifierKeyV1::zk_ams_key_image(
            zk_ams_namespace(20),
            PrivacyZkAmsKeyImageV1::new(nonzero(22)),
        )
        .expect("valid scoped key"),
        PrivacyStateItemRecordV1::zk_ams_verified_proof(
            PrivacyZkAmsRegistryBootstrapDigestV1::new(nonzero(24)),
            PrivacyStatementDigestV1::new(nonzero(23)),
            1,
            0,
        )
        .expect("valid provenance"),
    );

    let error = validate_privacy_persisted_state_v1(
        &PrivacyConsensusPolicyV1::taira_default(),
        &activations.view(),
        &pgc_accounts.view(),
        &pgc_pool_invariants.view(),
        &nullifiers.view(),
        &commitments.view(),
        &roots.view(),
        &root_heads.view(),
    )
    .expect_err("an unregistered protocol cannot own persisted state");
    assert!(error.contains("unregistered protocol"), "{error}");
}

#[test]
fn bootle_lantern_policy_key_is_exact_role_separated_and_canonical() {
    let issuer_id = PrivacyIssuerIdV1::new(nonzero(0xB1));
    let policy_id = PrivacyPolicyIdV1::new(nonzero(0xB2));
    let key = PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(issuer_id, policy_id)
        .expect("nonzero Bootle/Lantern key");

    assert_eq!(
        key.protocol_id(),
        PrivacyProtocolIdV1::IrohaBootleLanternAnoncredV1
    );
    assert_eq!(
        key.bootle_lantern_issuer_policy_identity(),
        Some((issuer_id, policy_id))
    );
    assert_eq!(key.zk_ams_namespace(), None);
    assert!(
        PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(
            PrivacyIssuerIdV1::new([0; 32]),
            policy_id,
        )
        .is_err()
    );
    assert!(
        PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(
            issuer_id,
            PrivacyPolicyIdV1::new([0; 32]),
        )
        .is_err()
    );

    let mut encoded_json = String::new();
    key.encode_json_key(&mut encoded_json);
    let encoded = norito::json::from_json::<String>(&encoded_json).expect("canonical key string");
    assert_eq!(
        PrivacyCommitmentKeyV1::decode_json_key(&encoded).expect("canonical key roundtrip"),
        key
    );
    assert!(
        PrivacyCommitmentKeyV1::decode_json_key(&encoded.to_ascii_lowercase()).is_err(),
        "lowercase storage-key hex must reject"
    );
    assert!(PrivacyCommitmentKeyV1::decode_json_key(&format!(" {encoded}")).is_err());
    assert!(PrivacyCommitmentKeyV1::decode_json_key(&format!("{encoded} ")).is_err());
    assert!(PrivacyCommitmentKeyV1::decode_json_key(&encoded[..encoded.len() - 1]).is_err());
    let mut trailing = hex::decode(&encoded).expect("canonical key hex");
    trailing.push(0);
    assert!(
        PrivacyCommitmentKeyV1::decode_json_key(&hex::encode_upper(trailing)).is_err(),
        "trailing Norito bytes must reject"
    );
}

#[test]
fn bootle_lantern_policy_loader_and_restore_reject_cross_role_and_corruption() {
    let policy =
        bootle_lantern_issuer_policy(0xB1, 0xB2, 1, BootleLanternIssuerPolicyLifecycleV1::Active);
    let issuer_id = policy.issuer_id;
    let policy_id = policy.policy_id;
    let key = PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(issuer_id, policy_id)
        .expect("Bootle/Lantern key");
    let record =
        PrivacyStateItemRecordV1::bootle_lantern_issuer_policy_governance(policy.clone(), 7)
            .expect("Bootle/Lantern governance record");

    let mut commitments = Storage::new();
    assert!(
        load_privacy_bootle_lantern_issuer_policy_v1(issuer_id, policy_id, &commitments.view())
            .expect_err("missing policy must reject")
            .contains("not registered")
    );
    commitments.insert(key, record.clone());
    assert_eq!(
        privacy_bootle_lantern_issuer_policy_count_v1(&commitments.view())
            .expect("bounded policy count"),
        1
    );
    assert_eq!(
        load_privacy_bootle_lantern_issuer_policy_v1(issuer_id, policy_id, &commitments.view())
            .expect("load canonical policy"),
        policy
    );
    assert_eq!(record.bootle_lantern_issuer_policy(), Some(&policy));
    assert!(
        validate_persisted_commitments(&commitments)
            .expect_err("Bootle/Lantern state requires executable protocol activation")
            .contains("unregistered protocol")
    );

    let mut wrong_role = Storage::new();
    wrong_role.insert(
        key,
        PrivacyStateItemRecordV1::zk_ace_policy_governance(
            zk_ace_policy_record(zk_ace_policy_id(1)),
            7,
        )
        .expect("valid cross-role record"),
    );
    assert!(
        load_privacy_bootle_lantern_issuer_policy_v1(issuer_id, policy_id, &wrong_role.view())
            .expect_err("cross-role record must reject")
            .contains("wrong-role")
    );
    let mismatched_policy =
        bootle_lantern_issuer_policy(0xB4, 0xB2, 1, BootleLanternIssuerPolicyLifecycleV1::Active);
    let mut mismatched = Storage::new();
    mismatched.insert(
        key,
        PrivacyStateItemRecordV1::bootle_lantern_issuer_policy_governance(mismatched_policy, 7)
            .expect("intrinsically valid mismatched policy"),
    );
    assert!(
        load_privacy_bootle_lantern_issuer_policy_v1(issuer_id, policy_id, &mismatched.view())
            .expect_err("key/record identity mismatch must reject")
            .contains("does not match")
    );

    let mut corrupted_policy = policy.clone();
    corrupted_policy.record_digest = PrivacyBootleLanternIssuerPolicyDigestV1::new(nonzero(0xB5));
    let mut corrupted = Storage::new();
    corrupted.insert(
        key,
        PrivacyStateItemRecordV1::BootleLanternIssuerPolicyGovernance {
            policy: corrupted_policy,
            admitted_at_height: 7,
        },
    );
    let error =
        load_privacy_bootle_lantern_issuer_policy_v1(issuer_id, policy_id, &corrupted.view())
            .expect_err("record digest corruption must reject");
    assert!(error.contains("is invalid"), "unexpected error: {error}");

    let mut wrong_parameter_digest = policy.clone();
    wrong_parameter_digest.issuer_parameter_digest = PrivacyParameterDigestV1::new(nonzero(0xB6));
    wrong_parameter_digest.record_digest = PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]);
    wrong_parameter_digest.record_digest = wrong_parameter_digest
        .computed_record_digest()
        .expect("recompute outer record digest");
    let mut corrupted_parameter = Storage::new();
    corrupted_parameter.insert(
        key,
        PrivacyStateItemRecordV1::BootleLanternIssuerPolicyGovernance {
            policy: wrong_parameter_digest,
            admitted_at_height: 7,
        },
    );
    let error = load_privacy_bootle_lantern_issuer_policy_v1(
        issuer_id,
        policy_id,
        &corrupted_parameter.view(),
    )
    .expect_err("issuer-parameter digest substitution must reject");
    assert!(error.contains("is invalid"), "unexpected error: {error}");

    let mut zero_height = Storage::new();
    zero_height.insert(
        key,
        PrivacyStateItemRecordV1::BootleLanternIssuerPolicyGovernance {
            policy,
            admitted_at_height: 0,
        },
    );
    assert!(
        load_privacy_bootle_lantern_issuer_policy_v1(issuer_id, policy_id, &zero_height.view())
            .expect_err("zero admission height must reject")
            .contains("admission height must be non-zero")
    );
}

#[test]
fn bootle_lantern_terminal_lifecycle_is_durable_but_unknown_json_state_rejects() {
    let revoked =
        bootle_lantern_issuer_policy(0xB1, 0xB2, 2, BootleLanternIssuerPolicyLifecycleV1::Revoked);
    let record = PrivacyStateItemRecordV1::bootle_lantern_issuer_policy_governance(revoked, 8)
        .expect("terminal policy is valid durable state");
    record
        .validate()
        .expect("terminal policy record remains structurally valid");

    let encoded = norito::json::to_json(&record).expect("encode policy state record");
    let invalid_lifecycle = encoded.replacen("\"revoked\"", "\"reactivated\"", 1);
    assert_ne!(invalid_lifecycle, encoded, "fixture contains lifecycle tag");
    assert!(
        norito::json::from_json::<PrivacyStateItemRecordV1>(&invalid_lifecycle).is_err(),
        "unknown lifecycle encodings must reject without aliases"
    );

    let unknown_record_field = encoded.replacen(
        "\"admitted_at_height\":8",
        "\"admitted_at_height\":8,\"legacy\":true",
        1,
    );
    assert_ne!(
        unknown_record_field, encoded,
        "fixture contains the record content"
    );
    assert!(
        norito::json::from_json::<PrivacyStateItemRecordV1>(&unknown_record_field).is_err(),
        "unknown durable record fields must reject in the first release"
    );
}

#[test]
fn bootle_lantern_policy_count_accepts_cap_and_rejects_cap_plus_one() {
    let issuer_id = PrivacyIssuerIdV1::new(nonzero(0xB1));
    let template =
        bootle_lantern_issuer_policy(0xB1, 0xB2, 1, BootleLanternIssuerPolicyLifecycleV1::Active);
    let mut commitments = Storage::new();
    for index in 1..=BOOTLE_LANTERN_MAX_ISSUER_POLICIES_V1 {
        let index = u64::try_from(index).expect("policy cap fits u64");
        let policy_id = PrivacyPolicyIdV1::new(indexed_nonzero(0xB7, index));
        let mut policy = template.clone();
        policy.policy_id = policy_id;
        policy.record_digest = PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]);
        policy.record_digest = policy
            .computed_record_digest()
            .expect("canonical policy digest");
        commitments.insert(
            PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(issuer_id, policy_id)
                .expect("bounded policy key"),
            PrivacyStateItemRecordV1::bootle_lantern_issuer_policy_governance(policy, 7)
                .expect("bounded policy record"),
        );
    }
    assert_eq!(
        privacy_bootle_lantern_issuer_policy_count_v1(&commitments.view())
            .expect("exact global policy cap"),
        BOOTLE_LANTERN_MAX_ISSUER_POLICIES_V1
    );

    let over_index =
        u64::try_from(BOOTLE_LANTERN_MAX_ISSUER_POLICIES_V1).expect("policy cap fits u64") + 1;
    let over_policy_id = PrivacyPolicyIdV1::new(indexed_nonzero(0xB7, over_index));
    let mut over_policy = template;
    over_policy.policy_id = over_policy_id;
    over_policy.record_digest = PrivacyBootleLanternIssuerPolicyDigestV1::new([0; 32]);
    over_policy.record_digest = over_policy
        .computed_record_digest()
        .expect("canonical over-cap policy digest");
    commitments.insert(
        PrivacyCommitmentKeyV1::bootle_lantern_issuer_policy(issuer_id, over_policy_id)
            .expect("over-cap policy key"),
        PrivacyStateItemRecordV1::bootle_lantern_issuer_policy_governance(over_policy, 7)
            .expect("over-cap policy record"),
    );
    let error = privacy_bootle_lantern_issuer_policy_count_v1(&commitments.view())
        .expect_err("global policy cap plus one must reject");
    assert!(
        error.contains("issuer-policy count exceeds 4096"),
        "unexpected error: {error}"
    );
}

#[test]
fn vega_issuer_loader_rejects_missing_cross_role_key_mismatch_and_corrupt_snapshot() {
    let issuer_id = PrivacyIssuerIdV1::new(nonzero(0xC1));
    let record = vega_issuer_record(
        issuer_id,
        1,
        1,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    let key = PrivacyCommitmentKeyV1::vega_issuer_revision(issuer_id, 1)
        .expect("canonical Vega issuer key");
    assert_eq!(
        key.protocol_id(),
        PrivacyProtocolIdV1::VegaExistingCredentialZkV0
    );
    let state_record = PrivacyStateItemRecordV1::vega_issuer_governance(record, 7)
        .expect("canonical Vega governance provenance");
    assert_eq!(state_record.vega_issuer(), Some(&record));

    let mut commitments = Storage::new();
    assert!(
        load_privacy_vega_issuer_v1(issuer_id, &commitments.view())
            .expect_err("missing issuer must reject")
            .contains("not registered")
    );
    commitments.insert(key, state_record);
    assert_eq!(
        privacy_vega_issuer_record_count_v1(&commitments.view())
            .expect("bounded Vega issuer count"),
        1
    );
    assert_eq!(
        load_privacy_vega_issuer_v1(issuer_id, &commitments.view()).expect("canonical Vega issuer"),
        record
    );
    let registry_facts =
        privacy_vega_issuer_registry_facts_v1(record.issuer_public_key, &commitments.view())
            .expect("canonical Vega issuer registry facts");
    assert_eq!(registry_facts.record_count(), 1);
    assert_eq!(registry_facts.key_owner(), Some(issuer_id));

    let alias_issuer_id = PrivacyIssuerIdV1::new(nonzero(0xCF));
    let alias = PrivacyVegaIssuerRecordV1::new(
        alias_issuer_id,
        1,
        record.issuer_public_key,
        record.document_type,
        record.namespace,
        record.digest_algorithm,
        record.issuer_authentication_algorithm,
        record.device_authentication_algorithm,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    )
    .expect("self-consistent cross-lineage key alias");
    let alias_key = PrivacyCommitmentKeyV1::vega_issuer_revision(alias_issuer_id, 1)
        .expect("canonical alias revision key");
    let mut aliased = Storage::new();
    aliased.insert(
        key,
        PrivacyStateItemRecordV1::vega_issuer_governance(record, 7)
            .expect("canonical Vega governance provenance"),
    );
    aliased.insert(
        alias_key,
        PrivacyStateItemRecordV1::vega_issuer_governance(alias, 8)
            .expect("intrinsically valid alias provenance"),
    );
    let alias_error = privacy_vega_issuer_record_count_v1(&aliased.view())
        .expect_err("one P-256 key cannot own multiple issuer identities");
    assert!(
        alias_error.contains("assigned to multiple lineages"),
        "unexpected alias rejection: {alias_error}"
    );

    let rotated = vega_issuer_record(
        issuer_id,
        2,
        2,
        Some(record.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    let reactivated = vega_issuer_record(
        issuer_id,
        3,
        1,
        Some(rotated.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    let mut reused = Storage::new();
    for (revision, height) in [(record, 7), (rotated, 8), (reactivated, 9)] {
        reused.insert(
            PrivacyCommitmentKeyV1::vega_issuer_revision(revision.issuer_id, revision.record_epoch)
                .expect("canonical reused-key revision key"),
            PrivacyStateItemRecordV1::vega_issuer_governance(revision, height)
                .expect("intrinsically valid reused-key provenance"),
        );
    }
    let reuse_error = privacy_vega_issuer_record_count_v1(&reused.view())
        .expect_err("a Vega lineage cannot reactivate a retired issuer key");
    assert!(
        reuse_error.contains("reactivates a retired P-256 key"),
        "unexpected key-reactivation rejection: {reuse_error}"
    );

    let mut wrong_role = Storage::new();
    wrong_role.insert(
        key,
        PrivacyStateItemRecordV1::zk_ace_policy_governance(
            zk_ace_policy_record(zk_ace_policy_id(1)),
            7,
        )
        .expect("valid wrong-role provenance"),
    );
    assert!(
        load_privacy_vega_issuer_v1(issuer_id, &wrong_role.view())
            .expect_err("cross-role record must reject")
            .contains("wrong-role")
    );

    let mismatched = vega_issuer_record(
        PrivacyIssuerIdV1::new(nonzero(0xC2)),
        1,
        1,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    let mut mismatched_state = Storage::new();
    mismatched_state.insert(
        key,
        PrivacyStateItemRecordV1::vega_issuer_governance(mismatched, 7)
            .expect("intrinsically valid mismatched issuer"),
    );
    assert!(
        load_privacy_vega_issuer_v1(issuer_id, &mismatched_state.view())
            .expect_err("key/record mismatch must reject")
            .contains("differs from its record")
    );

    let mut corrupt_digest = record;
    corrupt_digest.record_digest.0[0] ^= 1;
    let mut corrupted = Storage::new();
    corrupted.insert(
        key,
        PrivacyStateItemRecordV1::VegaIssuerGovernance {
            record: corrupt_digest,
            admitted_at_height: 7,
        },
    );
    assert!(
        load_privacy_vega_issuer_v1(issuer_id, &corrupted.view())
            .expect_err("self-digest corruption must reject")
            .contains("is invalid")
    );

    let mut invalid_key_bytes = [u8::MAX; 33];
    invalid_key_bytes[0] = 0x02;
    let off_curve = PrivacyVegaIssuerRecordV1::new(
        issuer_id,
        1,
        PrivacyP256PointV1::new(invalid_key_bytes),
        record.document_type,
        record.namespace,
        record.digest_algorithm,
        record.issuer_authentication_algorithm,
        record.device_authentication_algorithm,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    )
    .expect("wire-level compressed shape is valid");
    let mut corrupted_key = Storage::new();
    corrupted_key.insert(
        key,
        PrivacyStateItemRecordV1::VegaIssuerGovernance {
            record: off_curve,
            admitted_at_height: 7,
        },
    );
    assert!(
        load_privacy_vega_issuer_v1(issuer_id, &corrupted_key.view())
            .expect_err("off-curve snapshot key must reject")
            .contains("invalid P-256 key")
    );
}

#[test]
fn vega_issuer_lineage_rejects_gaps_terminal_advancement_and_wrong_predecessor() {
    let issuer_id = PrivacyIssuerIdV1::new(nonzero(0xC3));
    let origin = vega_issuer_record(
        issuer_id,
        1,
        1,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    let insert = |storage: &mut Storage<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>,
                  record: PrivacyVegaIssuerRecordV1| {
        storage.insert(
            PrivacyCommitmentKeyV1::vega_issuer_revision(record.issuer_id, record.record_epoch)
                .expect("canonical Vega revision key"),
            PrivacyStateItemRecordV1::vega_issuer_governance(record, record.record_epoch)
                .expect("canonical Vega revision provenance"),
        );
    };

    let mut gap = Storage::new();
    insert(&mut gap, origin);
    insert(
        &mut gap,
        vega_issuer_record(
            issuer_id,
            3,
            2,
            Some(origin.record_digest),
            PrivacyVegaIssuerRecordLifecycleV1::Active,
        ),
    );
    assert!(
        privacy_vega_issuer_record_count_v1(&gap.view())
            .expect_err("skipped epoch must reject")
            .contains("successor epoch")
    );

    let revoked = vega_issuer_record(
        issuer_id,
        2,
        1,
        Some(origin.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Revoked,
    );
    let mut after_terminal = Storage::new();
    insert(&mut after_terminal, origin);
    insert(&mut after_terminal, revoked);
    insert(
        &mut after_terminal,
        vega_issuer_record(
            issuer_id,
            3,
            2,
            Some(revoked.record_digest),
            PrivacyVegaIssuerRecordLifecycleV1::Active,
        ),
    );
    assert!(
        privacy_vega_issuer_record_count_v1(&after_terminal.view())
            .expect_err("terminal lineage cannot advance")
            .contains("not active")
    );

    let mut wrong_predecessor = Storage::new();
    insert(&mut wrong_predecessor, origin);
    insert(
        &mut wrong_predecessor,
        vega_issuer_record(
            issuer_id,
            2,
            2,
            Some(PrivacyVegaIssuerRecordDigestV1::new(nonzero(0xC4))),
            PrivacyVegaIssuerRecordLifecycleV1::Active,
        ),
    );
    assert!(
        privacy_vega_issuer_record_count_v1(&wrong_predecessor.view())
            .expect_err("substituted predecessor must reject")
            .contains("predecessor digest")
    );
}

#[test]
fn vega_issuer_registry_accepts_exact_caps_and_rejects_cap_plus_one() {
    let mut lineage = Storage::new();
    let issuer_id = PrivacyIssuerIdV1::new(nonzero(0xC5));
    let mut current = vega_issuer_record(
        issuer_id,
        1,
        1,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    for epoch in 1..=VEGA_MAX_ISSUER_RECORD_REVISIONS_PER_LINEAGE_V1 {
        let epoch = u64::try_from(epoch).expect("lineage cap fits u64");
        if epoch > 1 {
            current = vega_issuer_record(
                issuer_id,
                epoch,
                epoch,
                Some(current.record_digest),
                PrivacyVegaIssuerRecordLifecycleV1::Active,
            );
        }
        lineage.insert(
            PrivacyCommitmentKeyV1::vega_issuer_revision(issuer_id, epoch)
                .expect("bounded Vega lineage key"),
            PrivacyStateItemRecordV1::vega_issuer_governance(current, 7)
                .expect("bounded Vega lineage record"),
        );
    }
    assert_eq!(
        privacy_vega_issuer_record_count_v1(&lineage.view()).expect("exact per-lineage cap"),
        VEGA_MAX_ISSUER_RECORD_REVISIONS_PER_LINEAGE_V1
    );
    let over_epoch =
        u64::try_from(VEGA_MAX_ISSUER_RECORD_REVISIONS_PER_LINEAGE_V1).expect("cap fits u64") + 1;
    let over = vega_issuer_record(
        issuer_id,
        over_epoch,
        over_epoch,
        Some(current.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    lineage.insert(
        PrivacyCommitmentKeyV1::vega_issuer_revision(issuer_id, over_epoch)
            .expect("over-cap Vega lineage key"),
        PrivacyStateItemRecordV1::vega_issuer_governance(over, 7)
            .expect("over-cap Vega lineage record"),
    );
    assert!(
        privacy_vega_issuer_record_count_v1(&lineage.view())
            .expect_err("per-lineage cap plus one must reject")
            .contains("exceeds 64 revisions")
    );

    let mut global = Storage::new();
    for index in 1..=VEGA_MAX_ISSUER_RECORDS_V1 {
        let index = u64::try_from(index).expect("global cap fits u64");
        let issuer_id = PrivacyIssuerIdV1::new(indexed_nonzero(0xC6, index));
        let record = vega_issuer_record(
            issuer_id,
            1,
            index,
            None,
            PrivacyVegaIssuerRecordLifecycleV1::Active,
        );
        global.insert(
            PrivacyCommitmentKeyV1::vega_issuer_revision(issuer_id, 1)
                .expect("bounded global Vega key"),
            PrivacyStateItemRecordV1::vega_issuer_governance(record, 7)
                .expect("bounded global Vega record"),
        );
    }
    assert_eq!(
        privacy_vega_issuer_record_count_v1(&global.view()).expect("exact global Vega cap"),
        VEGA_MAX_ISSUER_RECORDS_V1
    );
    let over_index = u64::try_from(VEGA_MAX_ISSUER_RECORDS_V1).expect("global cap fits u64") + 1;
    let over_issuer = PrivacyIssuerIdV1::new(indexed_nonzero(0xC6, over_index));
    let over_record = vega_issuer_record(
        over_issuer,
        1,
        over_index,
        None,
        PrivacyVegaIssuerRecordLifecycleV1::Active,
    );
    global.insert(
        PrivacyCommitmentKeyV1::vega_issuer_revision(over_issuer, 1)
            .expect("over-cap global Vega key"),
        PrivacyStateItemRecordV1::vega_issuer_governance(over_record, 7)
            .expect("over-cap global Vega record"),
    );
    assert!(
        privacy_vega_issuer_record_count_v1(&global.view())
            .expect_err("global Vega cap plus one must reject")
            .contains("revision count exceeds 4096")
    );
}

#[test]
fn zk_ace_storage_keys_are_scoped_role_separated_and_nonzero() {
    let policy_a = zk_ace_policy_id(1);
    let policy_b = zk_ace_policy_id(2);
    let replay = PrivacyNullifierV1::new(nonzero(21));

    let policy_key = PrivacyCommitmentKeyV1::zk_ace_policy(policy_a).expect("nonzero policy key");
    assert_eq!(
        policy_key.protocol_id(),
        PrivacyProtocolIdV1::ZkAcePqAuthorizationV0
    );
    assert_eq!(policy_key.zk_ams_namespace(), None);
    assert!(PrivacyCommitmentKeyV1::zk_ace_policy(PrivacyPolicyIdV1::new([0; 32])).is_err());

    let replay_a =
        PrivacyNullifierKeyV1::zk_ace_replay(policy_a, replay).expect("scoped replay key");
    let replay_b =
        PrivacyNullifierKeyV1::zk_ace_replay(policy_b, replay).expect("scoped replay key");
    assert_ne!(
        replay_a, replay_b,
        "the same nullifier in distinct policy lineages must not alias"
    );
    assert_eq!(
        replay_a.protocol_id(),
        PrivacyProtocolIdV1::ZkAcePqAuthorizationV0
    );
    assert_eq!(replay_a.zk_ams_namespace(), None);
    assert!(
        PrivacyNullifierKeyV1::zk_ace_replay(PrivacyPolicyIdV1::new([0; 32]), replay,).is_err()
    );
    assert!(
        PrivacyNullifierKeyV1::zk_ace_replay(policy_a, PrivacyNullifierV1::new([0; 32])).is_err()
    );

    let mut encoded = String::new();
    replay_a.encode_json_key(&mut encoded);
    let canonical = norito::json::from_json::<String>(&encoded).expect("JSON key string");
    assert_eq!(
        PrivacyNullifierKeyV1::decode_json_key(&canonical).expect("decode canonical key"),
        replay_a
    );
}

#[test]
fn zk_x509_certificate_nullifier_keys_are_policy_scoped_role_closed_and_canonical() {
    let namespace_a = x509_namespace();
    let namespace_b = PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::IrohaZkX509StarkP256V0,
        PrivacyNamespaceScopeV1::TrustAnchorPolicy(PrivacyTrustAnchorPolicyNamespaceV1 {
            trust_anchor_id: PrivacyIssuerIdV1::new(nonzero(41)),
            policy_id: PrivacyPolicyIdV1::new(nonzero(43)),
        }),
    );
    let nullifier = PrivacyNullifierV1::new(nonzero(44));
    let key_a = PrivacyNullifierKeyV1::zk_x509_certificate_nullifier(namespace_a, nullifier)
        .expect("canonical X.509 replay key A");
    let key_b = PrivacyNullifierKeyV1::zk_x509_certificate_nullifier(namespace_b, nullifier)
        .expect("canonical X.509 replay key B");

    assert_ne!(
        key_a, key_b,
        "the same certificate nullifier in distinct policy lineages must not alias"
    );
    assert_eq!(
        key_a.protocol_id(),
        PrivacyProtocolIdV1::IrohaZkX509StarkP256V0
    );
    assert_eq!(
        key_a.zk_x509_certificate_identity(),
        Some((namespace_a, nullifier))
    );
    assert_eq!(key_a.zk_ams_namespace(), None);
    assert_eq!(key_a.proof_managed_identity(), None);
    assert!(
        PrivacyNullifierKeyV1::zk_x509_certificate_nullifier(x509_ca_namespace(), nullifier,)
            .is_err(),
        "trust-anchor-only namespaces cannot consume certificate nullifiers"
    );
    assert!(
        PrivacyNullifierKeyV1::zk_x509_certificate_nullifier(
            namespace_a,
            PrivacyNullifierV1::new([0; 32]),
        )
        .is_err()
    );
    assert!(
        PrivacyNullifierKeyV1::proof_managed_nullifier(namespace_a, nullifier).is_err(),
        "X.509 replay state must not alias the proof-managed pool role"
    );
    assert!(
        PrivacyNullifierKeyV1::zk_x509_certificate_nullifier(
            PrivacyNamespaceV1::new(
                PrivacyProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
                namespace_a.scope(),
            ),
            nullifier,
        )
        .is_err(),
        "a TrustAnchorPolicy scope cannot be relabelled under another protocol"
    );
    assert!(
        PrivacyNullifierKeyV1::zk_x509_certificate_nullifier_range(namespace_a).contains(&key_a)
    );
    assert!(
        !PrivacyNullifierKeyV1::zk_x509_certificate_nullifier_range(namespace_b).contains(&key_a)
    );

    let mut encoded_json = String::new();
    key_a.encode_json_key(&mut encoded_json);
    let encoded = norito::json::from_json::<String>(&encoded_json).expect("canonical key string");
    assert_eq!(
        PrivacyNullifierKeyV1::decode_json_key(&encoded)
            .expect("canonical X.509 replay-key roundtrip"),
        key_a
    );
    assert!(PrivacyNullifierKeyV1::decode_json_key(&encoded.to_ascii_lowercase()).is_err());
    assert!(PrivacyNullifierKeyV1::decode_json_key(&format!(" {encoded}")).is_err());
    assert!(PrivacyNullifierKeyV1::decode_json_key(&format!("{encoded} ")).is_err());
    assert!(PrivacyNullifierKeyV1::decode_json_key(&encoded[..encoded.len() - 1]).is_err());
    let mut trailing = hex::decode(&encoded).expect("canonical key hex");
    trailing.push(0);
    assert!(
        PrivacyNullifierKeyV1::decode_json_key(&hex::encode_upper(trailing)).is_err(),
        "trailing Norito bytes must reject"
    );
}

#[test]
fn zk_x509_certificate_nullifier_provenance_is_complete_and_strict() {
    let record = PrivacyStateItemRecordV1::zk_x509_verified_certificate_nullifier(
        PrivacyZkX509TrustAnchorRecordDigestV1::new(nonzero(51)),
        2,
        PrivacyZkX509CertificatePolicyRecordDigestV1::new(nonzero(52)),
        3,
        PrivacyZkX509CrlRecordDigestV1::new(nonzero(53)),
        4,
        PrivacyStatementDigestV1::new(nonzero(54)),
        5,
        6,
    )
    .expect("complete X.509 replay provenance");
    record.validate().expect("canonical provenance validates");

    let encoded = norito::json::to_json(&record).expect("encode X.509 replay provenance");
    assert_eq!(
        norito::json::from_json::<PrivacyStateItemRecordV1>(&encoded)
            .expect("decode exact X.509 replay provenance"),
        record
    );
    let unknown_origin = encoded.replacen(
        "\"zk_x509_verified_certificate_nullifier\"",
        "\"zk_x509_verified_certificate_nullifier_legacy\"",
        1,
    );
    assert_ne!(
        unknown_origin, encoded,
        "fixture must contain the closed provenance origin"
    );
    assert!(
        norito::json::from_json::<PrivacyStateItemRecordV1>(&unknown_origin).is_err(),
        "unknown provenance origins must reject"
    );
    let unknown_field = encoded.replacen(
        "\"action_index\":6",
        "\"action_index\":6,\"legacy\":true",
        1,
    );
    assert_ne!(
        unknown_field, encoded,
        "fixture must contain the action index"
    );
    assert!(
        norito::json::from_json::<PrivacyStateItemRecordV1>(&unknown_field).is_err(),
        "first-release durable provenance rejects unknown fields"
    );

    let mut malformed = record.clone();
    let PrivacyStateItemRecordV1::ZkX509VerifiedCertificateNullifier {
        trust_anchor_record_digest,
        ..
    } = &mut malformed
    else {
        unreachable!("fixture has the X.509 replay role")
    };
    *trust_anchor_record_digest = PrivacyZkX509TrustAnchorRecordDigestV1::new([0; 32]);
    assert!(malformed.validate().is_err());

    let mut malformed = record.clone();
    let PrivacyStateItemRecordV1::ZkX509VerifiedCertificateNullifier {
        trust_anchor_record_epoch,
        ..
    } = &mut malformed
    else {
        unreachable!("fixture has the X.509 replay role")
    };
    *trust_anchor_record_epoch = 0;
    assert!(malformed.validate().is_err());

    let mut malformed = record.clone();
    let PrivacyStateItemRecordV1::ZkX509VerifiedCertificateNullifier {
        certificate_policy_record_digest,
        ..
    } = &mut malformed
    else {
        unreachable!("fixture has the X.509 replay role")
    };
    *certificate_policy_record_digest = PrivacyZkX509CertificatePolicyRecordDigestV1::new([0; 32]);
    assert!(malformed.validate().is_err());

    let mut malformed = record.clone();
    let PrivacyStateItemRecordV1::ZkX509VerifiedCertificateNullifier {
        certificate_policy_record_epoch,
        ..
    } = &mut malformed
    else {
        unreachable!("fixture has the X.509 replay role")
    };
    *certificate_policy_record_epoch = 0;
    assert!(malformed.validate().is_err());

    let mut malformed = record.clone();
    let PrivacyStateItemRecordV1::ZkX509VerifiedCertificateNullifier {
        crl_record_digest, ..
    } = &mut malformed
    else {
        unreachable!("fixture has the X.509 replay role")
    };
    *crl_record_digest = PrivacyZkX509CrlRecordDigestV1::new([0; 32]);
    assert!(malformed.validate().is_err());

    let mut malformed = record.clone();
    let PrivacyStateItemRecordV1::ZkX509VerifiedCertificateNullifier {
        crl_record_epoch, ..
    } = &mut malformed
    else {
        unreachable!("fixture has the X.509 replay role")
    };
    *crl_record_epoch = 0;
    assert!(malformed.validate().is_err());

    let mut malformed = record.clone();
    let PrivacyStateItemRecordV1::ZkX509VerifiedCertificateNullifier {
        statement_digest, ..
    } = &mut malformed
    else {
        unreachable!("fixture has the X.509 replay role")
    };
    *statement_digest = PrivacyStatementDigestV1::new([0; 32]);
    assert!(malformed.validate().is_err());

    let mut malformed = record;
    let PrivacyStateItemRecordV1::ZkX509VerifiedCertificateNullifier {
        admitted_at_height, ..
    } = &mut malformed
    else {
        unreachable!("fixture has the X.509 replay role")
    };
    *admitted_at_height = 0;
    assert!(malformed.validate().is_err());
}

#[test]
fn proof_managed_pool_keys_are_closed_scoped_and_nonzero() {
    let fcmp_a = fcmp_namespace(0xC1);
    let fcmp_b = fcmp_namespace(0xC2);
    let ivm = ivm_private_note_namespace(0xC1, 0xC3);
    let pq = pq_masp_namespace(0xC1);
    let commitment = PrivacyCommitmentV1::new(nonzero(0xC4));
    let nullifier = PrivacyNullifierV1::new(nonzero(0xC5));

    for (namespace, protocol_id, role) in [
        (
            ivm,
            PrivacyProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
            PrivacyRootRoleV1::ProgramState,
        ),
        (
            pq,
            PrivacyProtocolIdV1::PqMaspStarkV0,
            PrivacyRootRoleV1::NoteCommitmentAnchor,
        ),
    ] {
        assert_eq!(
            proof_managed_pool_root_role_v1(namespace).expect("closed pool namespace"),
            role
        );
        let config =
            PrivacyCommitmentKeyV1::proof_managed_pool_config(namespace).expect("typed config key");
        let output = PrivacyCommitmentKeyV1::proof_managed_pool_commitment(namespace, commitment)
            .expect("typed commitment key");
        let replay = PrivacyNullifierKeyV1::proof_managed_nullifier(namespace, nullifier)
            .expect("typed nullifier key");
        assert_eq!(config.protocol_id(), protocol_id);
        assert_eq!(output.protocol_id(), protocol_id);
        assert_eq!(replay.protocol_id(), protocol_id);
        assert_eq!(config.proof_managed_namespace(), Some(namespace));
        assert_eq!(output.proof_managed_namespace(), Some(namespace));
        assert_eq!(
            replay.proof_managed_identity(),
            Some((namespace, nullifier))
        );
        assert!(
            PrivacyCommitmentKeyV1::proof_managed_pool_commitment(
                namespace,
                PrivacyCommitmentV1::new([0; 32]),
            )
            .is_err()
        );
        assert!(
            PrivacyNullifierKeyV1::proof_managed_nullifier(
                namespace,
                PrivacyNullifierV1::new([0; 32]),
            )
            .is_err()
        );
    }

    assert_eq!(
        proof_managed_pool_root_role_v1(fcmp_a).expect("closed FCMP++ namespace"),
        PrivacyRootRoleV1::OutputSet
    );
    let fcmp_output_id = PrivacyFcmpOutputIdV1::new(nonzero(0xC4));
    let fcmp_key_image = PrivacyFcmpKeyImageV1::new(nonzero(0xC5));
    let fcmp_config =
        PrivacyCommitmentKeyV1::proof_managed_pool_config(fcmp_a).expect("FCMP++ config key");
    let same_fcmp_a =
        PrivacyCommitmentKeyV1::fcmp_output(fcmp_a, fcmp_output_id).expect("FCMP++ key A");
    let same_fcmp_b =
        PrivacyCommitmentKeyV1::fcmp_output(fcmp_b, fcmp_output_id).expect("FCMP++ key B");
    let fcmp_replay =
        PrivacyNullifierKeyV1::fcmp_key_image(fcmp_a, fcmp_key_image).expect("FCMP++ replay key");
    assert_eq!(
        fcmp_config.protocol_id(),
        PrivacyProtocolIdV1::MoneroFcmpPlusPlusV1
    );
    assert_eq!(
        same_fcmp_a.protocol_id(),
        PrivacyProtocolIdV1::MoneroFcmpPlusPlusV1
    );
    assert_eq!(
        fcmp_replay.protocol_id(),
        PrivacyProtocolIdV1::MoneroFcmpPlusPlusV1
    );
    assert_eq!(fcmp_config.proof_managed_namespace(), Some(fcmp_a));
    assert_eq!(same_fcmp_a.proof_managed_namespace(), Some(fcmp_a));
    assert_eq!(fcmp_replay.fcmp_identity(), Some((fcmp_a, fcmp_key_image)));
    assert!(
        PrivacyCommitmentKeyV1::fcmp_output(fcmp_a, PrivacyFcmpOutputIdV1::new([0; 32]),).is_err()
    );
    assert!(
        PrivacyNullifierKeyV1::fcmp_key_image(fcmp_a, PrivacyFcmpKeyImageV1::new([0; 32]),)
            .is_err()
    );
    assert!(PrivacyCommitmentKeyV1::proof_managed_pool_commitment(fcmp_a, commitment).is_err());
    assert!(PrivacyNullifierKeyV1::proof_managed_nullifier(fcmp_a, nullifier).is_err());

    let same_ivm = PrivacyCommitmentKeyV1::proof_managed_pool_commitment(ivm, commitment)
        .expect("private-IVM key");
    let same_pq =
        PrivacyCommitmentKeyV1::proof_managed_pool_commitment(pq, commitment).expect("PQ-MASP key");
    assert_ne!(same_fcmp_a, same_fcmp_b);
    assert_ne!(same_fcmp_a, same_ivm);
    assert_ne!(same_fcmp_a, same_pq);

    assert!(PrivacyCommitmentKeyV1::proof_managed_pool_config(orchard_namespace(0xC1)).is_err());
    assert!(
        PrivacyNullifierKeyV1::proof_managed_nullifier(zk_ams_namespace(0xC1), nullifier,).is_err()
    );

    let item = PrivacyStateItemRecordV1::proof_managed_pool_bootstrap_commitment(
        PrivacyProofManagedPoolBootstrapDigestV1::new(nonzero(0xC6)),
        0,
        7,
    )
    .expect("canonical bootstrap item");
    let encoded = norito::json::to_json(&item).expect("encode bootstrap item");
    let unknown = encoded.replacen(
        "\"admitted_at_height\":7",
        "\"admitted_at_height\":7,\"legacy\":true",
        1,
    );
    assert_ne!(unknown, encoded);
    assert!(
        norito::json::from_json::<PrivacyStateItemRecordV1>(&unknown).is_err(),
        "first-release durable records reject unknown legacy fields"
    );
}

#[test]
fn proof_managed_note_frontier_is_durable_bounded_and_self_authenticating() {
    let asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("privacy", "universal").expect("domain"),
        Name::from_str("private_note").expect("asset name"),
    );
    let bootstrap = PrivacyProofManagedPoolBootstrapV1::IrohaIvmPrivateNoteStarkV1(
        iroha_data_model::privacy::PrivacyIvmPrivateNotePoolBootstrapV1 {
            pool_id: PrivacyPoolIdV1::new(nonzero(0xC7)),
            asset_definition_id,
            reserve_account: account(0xC8),
            program_id: iroha_data_model::privacy::PrivacyProgramIdV1::new(nonzero(0xC9)),
            initial_note_commitments: vec![
                PrivacyCommitmentV1::new(nonzero(0xCA)),
                PrivacyCommitmentV1::new(nonzero(0xCB)),
            ],
        },
    );
    let bootstrap_digest = bootstrap.digest().expect("canonical bootstrap digest");
    let initial_root = crate::privacy_engines::proof_managed_pool_initial_root_v1(&bootstrap)
        .expect("native IVM frontier");
    let origin_record = PrivacyStateItemRecordV1::proof_managed_pool_bootstrap(
        bootstrap.clone(),
        bootstrap_digest,
        initial_root,
        7,
    )
    .expect("canonical origin record");
    origin_record.validate().expect("origin record validates");
    let (_, observed_digest, observed_root, origin_state, admitted_at_height) = origin_record
        .proof_managed_pool_bootstrap_ref()
        .expect("typed config record");
    assert_eq!(observed_digest, bootstrap_digest);
    assert_eq!(observed_root, initial_root);
    assert_eq!(admitted_at_height, 7);
    let origin_state = origin_state
        .private_note()
        .expect("IVM pool carries compact frontier");
    assert_eq!(origin_state.namespace(), bootstrap.namespace());
    assert_eq!(origin_state.epoch(), 1);
    assert_eq!(origin_state.root(), initial_root);

    let successor = origin_state
        .advance(
            &bootstrap,
            &[
                PrivacyCommitmentV1::new(nonzero(0xCC)),
                PrivacyCommitmentV1::new(nonzero(0xCD)),
            ],
        )
        .expect("bounded successor");
    assert_eq!(successor.epoch(), 2);
    assert_ne!(successor.root(), initial_root);
    let successor_record = PrivacyStateItemRecordV1::proof_managed_pool_state(
        bootstrap.clone(),
        bootstrap_digest,
        initial_root,
        PrivacyProofManagedPoolAccumulatorStateV1::PrivateNote(successor.clone()),
        7,
    )
    .expect("durable successor record");
    successor_record
        .validate()
        .expect("successor compact frontier reconstructs");

    let mut substituted_root = successor.clone();
    substituted_root.root.0[0] ^= 1;
    assert!(
        PrivacyStateItemRecordV1::proof_managed_pool_state(
            bootstrap.clone(),
            bootstrap_digest,
            initial_root,
            PrivacyProofManagedPoolAccumulatorStateV1::PrivateNote(substituted_root),
            7,
        )
        .is_err(),
        "substituted compact-frontier root must reject"
    );

    let mut impossible_epoch = successor.clone();
    impossible_epoch.epoch = 4;
    assert!(
        PrivacyStateItemRecordV1::proof_managed_pool_state(
            bootstrap.clone(),
            bootstrap_digest,
            initial_root,
            PrivacyProofManagedPoolAccumulatorStateV1::PrivateNote(impossible_epoch),
            7,
        )
        .is_err(),
        "tree size inconsistent with transition epoch must reject"
    );

    let mut cross_namespace = successor;
    cross_namespace.namespace = pq_masp_namespace(0xC7);
    assert!(
        PrivacyStateItemRecordV1::proof_managed_pool_state(
            bootstrap.clone(),
            bootstrap_digest,
            initial_root,
            PrivacyProofManagedPoolAccumulatorStateV1::PrivateNote(cross_namespace),
            7,
        )
        .is_err(),
        "cross-protocol frontier substitution must reject"
    );

    let encoded = norito::json::to_json(&successor_record).expect("encode successor record");
    let unknown_nested = encoded.replacen(
        "\"tree_size\":4",
        "\"tree_size\":4,\"legacy_frontier\":[]",
        1,
    );
    assert_ne!(unknown_nested, encoded, "fixture contains frontier size");
    assert!(
        norito::json::from_json::<PrivacyStateItemRecordV1>(&unknown_nested).is_err(),
        "unknown nested durable frontier fields must reject"
    );
}

#[test]
fn proof_managed_snapshot_rejects_frontier_commitment_divergence_after_restart() {
    let mut fixture = proof_managed_persisted_fixture();
    let origin = fixture.load().expect("coherent proof-managed origin");
    assert_eq!(origin.current_epoch(), 1);
    assert_eq!(origin.current_root(), fixture.initial_root);
    assert_eq!(
        origin
            .accumulator_state()
            .expect("IVM accumulator")
            .tree_size(),
        2
    );

    let commitments_json = norito::json::to_json(&fixture.commitments).expect("encode commitments");
    let roots_json = norito::json::to_json(&fixture.roots).expect("encode roots");
    let heads_json = norito::json::to_json(&fixture.root_heads).expect("encode heads");
    fixture.commitments = norito::json::from_json(&commitments_json).expect("restore commitments");
    fixture.roots = norito::json::from_json(&roots_json).expect("restore roots");
    fixture.root_heads = norito::json::from_json(&heads_json).expect("restore heads");
    fixture
        .load()
        .expect("snapshot round-trip preserves the authenticated frontier");

    let mut extra = proof_managed_persisted_fixture();
    let extra_commitment = PrivacyCommitmentV1::new(nonzero(0xB6));
    extra.commitments.insert(
        PrivacyCommitmentKeyV1::proof_managed_pool_commitment(extra.namespace, extra_commitment)
            .expect("extra commitment key"),
        PrivacyStateItemRecordV1::proof_managed_pool_verified_commitment(
            extra.bootstrap_digest,
            PrivacyStatementDigestV1::new(nonzero(0xB7)),
            2,
            0,
            2,
            1,
            1,
            8,
            0,
        )
        .expect("extra item"),
    );
    let error = extra.load().expect_err("uncommitted output must reject");
    assert!(
        error.contains("output epochs"),
        "uncommitted output must fail the persisted epoch/head binding, got `{error}`"
    );

    let outputs = [
        PrivacyCommitmentV1::new(nonzero(0xB8)),
        PrivacyCommitmentV1::new(nonzero(0xB9)),
    ];
    fixture.advance(&outputs);
    let advanced = fixture.load().expect("coherent proof-managed successor");
    assert_eq!(advanced.current_epoch(), 2);
    assert_eq!(
        advanced
            .accumulator_state()
            .expect("IVM successor accumulator")
            .tree_size(),
        4
    );
    assert!(
        advanced.contains_retained_root(1, fixture.initial_root),
        "restart snapshot retains the historical proof anchor"
    );
    assert_eq!(
        advanced.retained_current_root(),
        Some((advanced.current_epoch(), advanced.current_root()))
    );

    let commitments_json =
        norito::json::to_json(&fixture.commitments).expect("encode advanced commitments");
    let roots_json = norito::json::to_json(&fixture.roots).expect("encode advanced roots");
    let heads_json =
        norito::json::to_json(&fixture.root_heads).expect("encode advanced root heads");
    fixture.commitments =
        norito::json::from_json(&commitments_json).expect("restart advanced commitments");
    fixture.roots = norito::json::from_json(&roots_json).expect("restart advanced roots");
    fixture.root_heads = norito::json::from_json(&heads_json).expect("restart advanced root heads");
    let restarted = fixture
        .load()
        .expect("restart preserves retained anchor and current frontier");
    assert!(restarted.contains_retained_root(1, fixture.initial_root));
    assert_eq!(
        restarted.retained_current_root(),
        Some((restarted.current_epoch(), restarted.current_root()))
    );
    let post_restart_output = PrivacyCommitmentV1::new(nonzero(0xBA));
    let post_restart_successor = restarted
        .derive_note_successor(&[post_restart_output])
        .expect("restart mutation uses the current compact frontier");
    assert_eq!(
        post_restart_successor.epoch(),
        restarted.current_epoch() + 1
    );
    assert_ne!(post_restart_successor.root(), restarted.current_root());

    let missing_key =
        PrivacyCommitmentKeyV1::proof_managed_pool_commitment(fixture.namespace, outputs[1])
            .expect("output key");
    fixture.remove_commitment(missing_key);
    let error = fixture.load().expect_err("omitted output must reject");
    assert!(
        error.contains("declares 2 outputs but restored 1"),
        "omitted output must fail at the exact declared batch arity: {error}"
    );

    let mut corrupted = proof_managed_persisted_fixture();
    let mut config = corrupted
        .commitments
        .view()
        .get(&corrupted.config_key)
        .expect("config")
        .clone();
    let PrivacyStateItemRecordV1::ProofManagedPoolBootstrap {
        accumulator_state: PrivacyProofManagedPoolAccumulatorStateV1::PrivateNote(state),
        ..
    } = &mut config
    else {
        panic!("IVM config must carry a compact frontier");
    };
    state.leaf.as_mut().expect("non-empty frontier")[0] ^= 1;
    corrupted.commitments.insert(corrupted.config_key, config);
    assert!(
        corrupted
            .load()
            .expect_err("mutated compact frontier must reject")
            .contains("compact frontier")
    );
}

#[test]
fn proof_managed_batch_identity_cannot_replay_with_different_arities() {
    let statement_digest = PrivacyStatementDigestV1::new(nonzero(0xBB));
    let origins = [
        ProofManagedCommitmentOriginV1::bootstrap(0, 7),
        ProofManagedCommitmentOriginV1::verified(statement_digest, 2, 0, 1, 1, 1, 10, 0),
        ProofManagedCommitmentOriginV1::verified(statement_digest, 3, 0, 2, 2, 1, 10, 0),
    ];
    assert!(
        validate_proof_managed_origin_sequence_v1(&origins, 1, 7, 2, 2)
            .expect_err("same proof/action identity cannot replay with different arities")
            .contains("replay verified provenance")
    );
}

#[test]
fn proof_managed_snapshot_rejects_append_order_epoch_and_role_corruption() {
    let outputs = [
        PrivacyCommitmentV1::new(nonzero(0xB8)),
        PrivacyCommitmentV1::new(nonzero(0xB9)),
    ];
    let output_key = |fixture: &ProofManagedPersistedFixture, index: usize| {
        PrivacyCommitmentKeyV1::proof_managed_pool_commitment(fixture.namespace, outputs[index])
            .expect("output key")
    };

    let mut duplicate_position = proof_managed_persisted_fixture();
    duplicate_position.advance(&outputs);
    let key = output_key(&duplicate_position, 1);
    let mut record = duplicate_position
        .commitments
        .view()
        .get(&key)
        .expect("second output")
        .clone();
    let PrivacyStateItemRecordV1::ProofManagedPoolVerifiedCommitment {
        append_position, ..
    } = &mut record
    else {
        panic!("output must carry commitment provenance");
    };
    *append_position = 2;
    duplicate_position.commitments.insert(key, record);
    assert!(
        duplicate_position
            .load()
            .expect_err("duplicate append position must reject")
            .contains("duplicate position")
    );

    let mut duplicate_output_index = proof_managed_persisted_fixture();
    duplicate_output_index.advance(&outputs);
    let key = output_key(&duplicate_output_index, 1);
    let mut record = duplicate_output_index
        .commitments
        .view()
        .get(&key)
        .expect("second output")
        .clone();
    let PrivacyStateItemRecordV1::ProofManagedPoolVerifiedCommitment { output_index, .. } =
        &mut record
    else {
        panic!("output must carry commitment provenance");
    };
    *output_index = 0;
    duplicate_output_index.commitments.insert(key, record);
    assert!(
        duplicate_output_index
            .load()
            .expect_err("duplicate output index must reject")
            .contains("statement order")
    );

    let mut future_epoch = proof_managed_persisted_fixture();
    future_epoch.advance(&outputs);
    let key = output_key(&future_epoch, 0);
    let mut record = future_epoch
        .commitments
        .view()
        .get(&key)
        .expect("first output")
        .clone();
    let PrivacyStateItemRecordV1::ProofManagedPoolVerifiedCommitment {
        successor_epoch, ..
    } = &mut record
    else {
        panic!("output must carry commitment provenance");
    };
    *successor_epoch = 3;
    future_epoch.commitments.insert(key, record);
    assert!(
        future_epoch
            .load()
            .expect_err("future output epoch must reject")
            .contains("epoch")
    );

    let mut wrong_role = proof_managed_persisted_fixture();
    wrong_role.advance(&outputs);
    let key = output_key(&wrong_role, 0);
    wrong_role.commitments.insert(
        key,
        PrivacyStateItemRecordV1::proof_managed_pool_verified_nullifier(
            wrong_role.bootstrap_digest,
            PrivacyStatementDigestV1::new(nonzero(0xBA)),
            1,
            1,
            12,
            0,
        )
        .expect("nullifier provenance"),
    );
    assert!(
        wrong_role
            .load()
            .expect_err("nullifier provenance under commitment key must reject")
            .contains("wrong-role")
    );

    let mut substituted_commitment = proof_managed_persisted_fixture();
    substituted_commitment.advance(&outputs);
    let original_key = output_key(&substituted_commitment, 0);
    let record = substituted_commitment
        .commitments
        .view()
        .get(&original_key)
        .expect("first output")
        .clone();
    substituted_commitment.remove_commitment(original_key);
    let replacement_key = PrivacyCommitmentKeyV1::proof_managed_pool_commitment(
        substituted_commitment.namespace,
        PrivacyCommitmentV1::new(nonzero(0xBA)),
    )
    .expect("replacement key");
    substituted_commitment
        .commitments
        .insert(replacement_key, record);
    assert!(
        substituted_commitment
            .load()
            .expect_err("position-preserving commitment substitution must reject")
            .contains("differs from its compact frontier")
    );

    let mut reordered_genesis = proof_managed_persisted_fixture();
    let genesis_key = PrivacyCommitmentKeyV1::proof_managed_pool_commitment(
        reordered_genesis.namespace,
        reordered_genesis
            .bootstrap
            .initial_note_commitments()
            .expect("private-note bootstrap commitments")[0],
    )
    .expect("genesis key");
    let mut record = reordered_genesis
        .commitments
        .view()
        .get(&genesis_key)
        .expect("first genesis commitment")
        .clone();
    let PrivacyStateItemRecordV1::ProofManagedPoolBootstrapCommitment { position, .. } =
        &mut record
    else {
        panic!("genesis commitment must carry bootstrap position");
    };
    *position = 1;
    reordered_genesis.commitments.insert(genesis_key, record);
    assert!(
        reordered_genesis
            .load()
            .expect_err("reordered genesis prefix must reject")
            .contains("duplicate position")
    );
}

#[test]
fn proof_managed_note_snapshot_rejects_mixed_root_and_declared_batch_arities() {
    let outputs = [
        PrivacyCommitmentV1::new(nonzero(0xBC)),
        PrivacyCommitmentV1::new(nonzero(0xBD)),
    ];
    for mut fixture in [
        proof_managed_persisted_fixture(),
        pq_masp_persisted_fixture(),
    ] {
        fixture.advance(&outputs);
        for output in outputs {
            let key =
                PrivacyCommitmentKeyV1::proof_managed_pool_commitment(fixture.namespace, output)
                    .expect("verified output key");
            let mut record = fixture
                .commitments
                .view()
                .get(&key)
                .expect("verified output")
                .clone();
            let PrivacyStateItemRecordV1::ProofManagedPoolVerifiedCommitment {
                output_count, ..
            } = &mut record
            else {
                panic!("verified output provenance");
            };
            *output_count = 1;
            fixture.commitments.insert(key, record);
        }
        let error = fixture
            .load()
            .expect_err("coherently truncated declared output arity must reject");
        assert!(
            error.contains("declares 1 outputs but restored 2"),
            "unexpected {:?} output-arity rejection: {error}",
            fixture.namespace.protocol_id()
        );

        let mut fixture = proof_managed_note_persisted_fixture(fixture.namespace.protocol_id());
        fixture.advance(&outputs);
        let (root_key, provenance) = fixture
            .roots
            .view()
            .iter()
            .last()
            .map(|(key, provenance)| (*key, *provenance))
            .expect("successor root");
        let PrivacyRootProvenanceV1::ProofManagedPoolSuccessor {
            bootstrap_digest,
            protocol_id,
            nullifier_count,
            output_count,
            admitted_at_height,
            action_index,
            parent_epoch,
            parent_root,
            ..
        } = provenance
        else {
            panic!("successor provenance");
        };
        let forged = PrivacyRootProvenanceV1::proof_managed_pool_successor(
            bootstrap_digest,
            protocol_id,
            PrivacyStatementDigestV1::new(nonzero(0xBE)),
            nullifier_count,
            output_count,
            admitted_at_height,
            action_index,
            parent_epoch,
            parent_root,
        )
        .expect("locally valid mixed successor provenance");
        fixture.roots.insert(root_key, forged);
        fixture.root_heads.insert(
            fixture.head_key,
            PrivacyRootHeadRecordV1::new(root_key.epoch(), root_key.root(), forged, None)
                .expect("forged but internally consistent head"),
        );
        let error = fixture
            .load()
            .expect_err("root/output batch provenance substitution must reject");
        assert!(
            error.contains("canonical output-batch provenance"),
            "unexpected {:?} root-provenance rejection: {error}",
            fixture.namespace.protocol_id()
        );
    }
}

#[test]
fn proof_managed_restore_requires_exact_replay_marker_batches() {
    let note_outputs = [
        PrivacyCommitmentV1::new(nonzero(0xC1)),
        PrivacyCommitmentV1::new(nonzero(0xC2)),
    ];
    for mut fixture in [
        proof_managed_persisted_fixture(),
        pq_masp_persisted_fixture(),
    ] {
        fixture.advance(&note_outputs);
        let output_key = PrivacyCommitmentKeyV1::proof_managed_pool_commitment(
            fixture.namespace,
            note_outputs[0],
        )
        .expect("verified note output key");
        let output_record = fixture
            .commitments
            .view()
            .get(&output_key)
            .expect("verified note output")
            .clone();
        let PrivacyStateItemRecordV1::ProofManagedPoolVerifiedCommitment {
            bootstrap_digest,
            statement_digest,
            nullifier_count,
            output_count,
            admitted_at_height,
            action_index,
            ..
        } = output_record
        else {
            panic!("verified note output provenance");
        };
        let mut nullifiers = Storage::new();
        let error = validate_proof_managed_fixture_maps(
            fixture.namespace.protocol_id(),
            &nullifiers,
            &fixture.commitments,
            &fixture.roots,
            &fixture.root_heads,
        )
        .expect_err("missing replay marker must reject");
        assert!(error.contains("declares 1 replay markers but restored 0"));

        let key = PrivacyNullifierKeyV1::proof_managed_nullifier(
            fixture.namespace,
            PrivacyNullifierV1::new(nonzero(0xC3)),
        )
        .expect("typed note nullifier");
        let exact = PrivacyStateItemRecordV1::proof_managed_pool_verified_nullifier(
            bootstrap_digest,
            statement_digest,
            nullifier_count,
            output_count,
            admitted_at_height,
            action_index,
        )
        .expect("exact replay provenance");
        nullifiers.insert(key, exact.clone());
        validate_proof_managed_fixture_maps(
            fixture.namespace.protocol_id(),
            &nullifiers,
            &fixture.commitments,
            &fixture.roots,
            &fixture.root_heads,
        )
        .expect("exact replay-marker batch restores");

        nullifiers.insert(
            key,
            PrivacyStateItemRecordV1::proof_managed_pool_verified_nullifier(
                bootstrap_digest,
                PrivacyStatementDigestV1::new(nonzero(0xC4)),
                nullifier_count,
                output_count,
                admitted_at_height,
                action_index,
            )
            .expect("locally valid mixed replay provenance"),
        );
        assert!(
            validate_proof_managed_fixture_maps(
                fixture.namespace.protocol_id(),
                &nullifiers,
                &fixture.commitments,
                &fixture.roots,
                &fixture.root_heads,
            )
            .expect_err("mixed replay-marker provenance must reject")
            .contains("orphaned or mixed")
        );

        nullifiers.insert(key, exact.clone());
        nullifiers.insert(
            PrivacyNullifierKeyV1::proof_managed_nullifier(
                fixture.namespace,
                PrivacyNullifierV1::new(nonzero(0xC5)),
            )
            .expect("second typed note nullifier"),
            exact,
        );
        assert!(
            validate_proof_managed_fixture_maps(
                fixture.namespace.protocol_id(),
                &nullifiers,
                &fixture.commitments,
                &fixture.roots,
                &fixture.root_heads,
            )
            .expect_err("surplus replay marker must reject")
            .contains("declares 1 replay markers but restored 2")
        );
    }

    let outputs = sorted_fcmp_output_tuples(&[51, 61]);
    let mut fixture = fcmp_persisted_fixture();
    fixture.advance_fcmp(&outputs);
    let output_key = PrivacyCommitmentKeyV1::fcmp_output(fixture.namespace, outputs[0].output_id())
        .expect("verified FCMP++ output key");
    let output_record = fixture
        .commitments
        .view()
        .get(&output_key)
        .expect("verified FCMP++ output")
        .clone();
    let PrivacyStateItemRecordV1::FcmpVerifiedOutput {
        bootstrap_digest,
        statement_digest,
        nullifier_count,
        output_count,
        admitted_at_height,
        action_index,
        ..
    } = output_record
    else {
        panic!("verified FCMP++ output provenance");
    };
    let mut nullifiers = Storage::new();
    assert!(
        validate_proof_managed_fixture_maps(
            fixture.namespace.protocol_id(),
            &nullifiers,
            &fixture.commitments,
            &fixture.roots,
            &fixture.root_heads,
        )
        .expect_err("missing FCMP++ key image must reject")
        .contains("declares 1 replay markers but restored 0")
    );
    let exact = PrivacyStateItemRecordV1::proof_managed_pool_verified_nullifier(
        bootstrap_digest,
        statement_digest,
        nullifier_count,
        output_count,
        admitted_at_height,
        action_index,
    )
    .expect("exact FCMP++ replay provenance");
    nullifiers.insert(
        PrivacyNullifierKeyV1::fcmp_key_image(
            fixture.namespace,
            PrivacyFcmpKeyImageV1::new(nonzero(0xC6)),
        )
        .expect("typed FCMP++ key image"),
        exact,
    );
    validate_proof_managed_fixture_maps(
        fixture.namespace.protocol_id(),
        &nullifiers,
        &fixture.commitments,
        &fixture.roots,
        &fixture.root_heads,
    )
    .expect("exact FCMP++ replay-marker batch restores");
}

#[test]
fn fcmp_snapshot_round_trip_rebuilds_complete_curve_frontier() {
    let mut fixture = fcmp_persisted_fixture();
    let origin = fixture.load().expect("coherent FCMP++ origin");
    assert_eq!(origin.namespace(), fixture.namespace);
    assert_eq!(origin.root_role(), PrivacyRootRoleV1::OutputSet);
    assert_eq!(origin.current_epoch(), 1);
    assert_eq!(origin.current_root(), fixture.initial_root);
    assert_eq!(origin.output_count(), 2);
    assert!(origin.accumulator_state().is_none());
    let origin_state = origin
        .fcmp_accumulator_state()
        .expect("FCMP++ curve frontier");
    assert_eq!(origin_state.epoch(), 1);
    assert_eq!(origin_state.tree_size(), 2);
    assert_eq!(
        origin_state.root().history_commitment(),
        fixture.initial_root
    );

    let commitments_json =
        norito::json::to_json(&fixture.commitments).expect("encode FCMP++ outputs");
    let roots_json = norito::json::to_json(&fixture.roots).expect("encode FCMP++ roots");
    let heads_json = norito::json::to_json(&fixture.root_heads).expect("encode FCMP++ head");
    fixture.commitments =
        norito::json::from_json(&commitments_json).expect("restore FCMP++ outputs");
    fixture.roots = norito::json::from_json(&roots_json).expect("restore FCMP++ roots");
    fixture.root_heads = norito::json::from_json(&heads_json).expect("restore FCMP++ root head");
    fixture
        .load()
        .expect("restored complete tuples rebuild the exact curve frontier");

    let outputs = sorted_fcmp_output_tuples(&[31, 41]);
    fixture.advance_fcmp(&outputs);
    let advanced = fixture.load().expect("coherent FCMP++ successor");
    assert_eq!(advanced.current_epoch(), 2);
    assert_eq!(advanced.output_count(), 4);
    assert!(advanced.accumulator_state().is_none());
    let state = advanced
        .fcmp_accumulator_state()
        .expect("FCMP++ successor frontier");
    assert_eq!(state.epoch(), 2);
    assert_eq!(state.tree_size(), 4);
    assert_eq!(state.root().history_commitment(), advanced.current_root());
}

#[test]
fn fcmp_snapshot_rejects_tuple_key_order_role_and_frontier_substitution() {
    let mut substituted_tuple = fcmp_persisted_fixture();
    let original = substituted_tuple
        .bootstrap
        .initial_fcmp_outputs()
        .expect("genesis outputs")[0];
    let key =
        PrivacyCommitmentKeyV1::fcmp_output(substituted_tuple.namespace, original.output_id())
            .expect("genesis key");
    let mut record = substituted_tuple
        .commitments
        .view()
        .get(&key)
        .expect("genesis output")
        .clone();
    let PrivacyStateItemRecordV1::FcmpBootstrapOutput { output, .. } = &mut record else {
        panic!("typed FCMP++ genesis provenance");
    };
    output.amount_commitment = fcmp_output_tuple(91).amount_commitment;
    assert_ne!(output.output_id(), original.output_id());
    substituted_tuple.commitments.insert(key, record);
    assert!(
        substituted_tuple
            .load()
            .expect_err("tuple substitution under an old id must reject")
            .contains("complete tuple")
    );

    let mut reordered = fcmp_persisted_fixture();
    let second = reordered
        .bootstrap
        .initial_fcmp_outputs()
        .expect("genesis outputs")[1];
    let key = PrivacyCommitmentKeyV1::fcmp_output(reordered.namespace, second.output_id())
        .expect("second genesis key");
    let mut record = reordered
        .commitments
        .view()
        .get(&key)
        .expect("second genesis output")
        .clone();
    let PrivacyStateItemRecordV1::FcmpBootstrapOutput { position, .. } = &mut record else {
        panic!("typed FCMP++ genesis provenance");
    };
    *position = 2;
    reordered.commitments.insert(key, record);
    assert!(
        reordered
            .load()
            .expect_err("duplicate FCMP++ append position must reject")
            .contains("duplicate position")
    );

    let mut foreign_note = fcmp_persisted_fixture();
    foreign_note.commitments.insert(
        PrivacyCommitmentKeyV1::ProofManagedPoolCommitment {
            namespace: foreign_note.namespace,
            commitment: PrivacyCommitmentV1::new(nonzero(0xD2)),
        },
        PrivacyStateItemRecordV1::proof_managed_pool_bootstrap_commitment(
            foreign_note.bootstrap_digest,
            2,
            7,
        )
        .expect("syntactically valid foreign note provenance"),
    );
    assert!(
        foreign_note
            .load()
            .expect_err("FCMP++ must reject a generic note key")
            .contains("foreign note-commitment")
    );

    let mut wrong_role = fcmp_persisted_fixture();
    let output = wrong_role
        .bootstrap
        .initial_fcmp_outputs()
        .expect("genesis outputs")[0];
    wrong_role.commitments.insert(
        PrivacyCommitmentKeyV1::fcmp_output(wrong_role.namespace, output.output_id())
            .expect("genesis key"),
        PrivacyStateItemRecordV1::proof_managed_pool_bootstrap_commitment(
            wrong_role.bootstrap_digest,
            0,
            7,
        )
        .expect("generic provenance"),
    );
    assert!(
        wrong_role
            .load()
            .expect_err("FCMP++ output key cannot carry note provenance")
            .contains("wrong-role")
    );

    let mut missing = fcmp_persisted_fixture();
    let output = missing
        .bootstrap
        .initial_fcmp_outputs()
        .expect("genesis outputs")[1];
    missing.remove_fcmp_output(output);
    assert!(
        missing
            .load()
            .expect_err("omitted FCMP++ genesis tuple must reject")
            .contains("omits a canonical genesis output")
    );

    let mut corrupted_frontier = fcmp_persisted_fixture();
    let mut config = corrupted_frontier
        .commitments
        .view()
        .get(&corrupted_frontier.config_key)
        .expect("FCMP++ config")
        .clone();
    let PrivacyStateItemRecordV1::ProofManagedPoolBootstrap {
        accumulator_state: PrivacyProofManagedPoolAccumulatorStateV1::Fcmp(state),
        ..
    } = &mut config
    else {
        panic!("FCMP++ config carries its curve frontier");
    };
    state.active_outputs[0] = fcmp_output_tuple(101);
    corrupted_frontier
        .commitments
        .insert(corrupted_frontier.config_key, config);
    assert!(
        corrupted_frontier
            .load()
            .expect_err("valid-point frontier substitution must reject")
            .contains("frontier")
    );

    let note_fixture = proof_managed_persisted_fixture();
    let note_commitments = note_fixture.commitments.view();
    let note_config = note_commitments
        .get(&note_fixture.config_key)
        .expect("private-note config");
    let PrivacyStateItemRecordV1::ProofManagedPoolBootstrap {
        accumulator_state: PrivacyProofManagedPoolAccumulatorStateV1::PrivateNote(note_state),
        ..
    } = note_config
    else {
        panic!("private-note fixture carries its SHA-256 frontier");
    };
    let mut cross_protocol = fcmp_persisted_fixture();
    let mut config = cross_protocol
        .commitments
        .view()
        .get(&cross_protocol.config_key)
        .expect("FCMP++ config")
        .clone();
    let PrivacyStateItemRecordV1::ProofManagedPoolBootstrap {
        accumulator_state, ..
    } = &mut config
    else {
        panic!("typed FCMP++ config");
    };
    *accumulator_state = PrivacyProofManagedPoolAccumulatorStateV1::PrivateNote(note_state.clone());
    cross_protocol
        .commitments
        .insert(cross_protocol.config_key, config);
    assert!(
        cross_protocol
            .load()
            .expect_err("FCMP++ cannot decode as a private-note frontier")
            .contains("foreign SHA-256")
    );
}

#[test]
fn fcmp_snapshot_rejects_verified_output_provenance_corruption() {
    let outputs = sorted_fcmp_output_tuples(&[31, 41]);

    let mut duplicate_position = fcmp_persisted_fixture();
    duplicate_position.advance_fcmp(&outputs);
    let second_key =
        PrivacyCommitmentKeyV1::fcmp_output(duplicate_position.namespace, outputs[1].output_id())
            .expect("second output key");
    let mut record = duplicate_position
        .commitments
        .view()
        .get(&second_key)
        .expect("second verified output")
        .clone();
    let PrivacyStateItemRecordV1::FcmpVerifiedOutput {
        append_position, ..
    } = &mut record
    else {
        panic!("verified FCMP++ provenance");
    };
    *append_position = 2;
    duplicate_position.commitments.insert(second_key, record);
    assert!(
        duplicate_position
            .load()
            .expect_err("duplicate verified append position must reject")
            .contains("duplicate position")
    );

    let mut duplicate_output_index = fcmp_persisted_fixture();
    duplicate_output_index.advance_fcmp(&outputs);
    let second_key = PrivacyCommitmentKeyV1::fcmp_output(
        duplicate_output_index.namespace,
        outputs[1].output_id(),
    )
    .expect("second output key");
    let mut record = duplicate_output_index
        .commitments
        .view()
        .get(&second_key)
        .expect("second verified output")
        .clone();
    let PrivacyStateItemRecordV1::FcmpVerifiedOutput { output_index, .. } = &mut record else {
        panic!("verified FCMP++ provenance");
    };
    *output_index = 0;
    duplicate_output_index
        .commitments
        .insert(second_key, record);
    assert!(
        duplicate_output_index
            .load()
            .expect_err("duplicate statement output index must reject")
            .contains("statement order")
    );

    let mut substituted_output = fcmp_persisted_fixture();
    substituted_output.advance_fcmp(&outputs);
    let first_key =
        PrivacyCommitmentKeyV1::fcmp_output(substituted_output.namespace, outputs[0].output_id())
            .expect("first output key");
    let mut record = substituted_output
        .commitments
        .view()
        .get(&first_key)
        .expect("first verified output")
        .clone();
    let PrivacyStateItemRecordV1::FcmpVerifiedOutput { output, .. } = &mut record else {
        panic!("verified FCMP++ provenance");
    };
    *output = fcmp_output_tuple(111);
    substituted_output.commitments.insert(first_key, record);
    assert!(
        substituted_output
            .load()
            .expect_err("position-preserving complete tuple substitution must reject")
            .contains("complete tuple")
    );

    let mut missing_output = fcmp_persisted_fixture();
    missing_output.advance_fcmp(&outputs);
    missing_output.remove_fcmp_output(outputs[1]);
    let error = missing_output
        .load()
        .expect_err("omitted verified FCMP++ output must reject");
    assert!(
        error.contains("declares 2 outputs but restored 1"),
        "omitted FCMP++ output must fail at the exact declared batch arity: {error}"
    );

    let mut wrong_arity = fcmp_persisted_fixture();
    wrong_arity.advance_fcmp(&outputs);
    for output in &outputs {
        let key = PrivacyCommitmentKeyV1::fcmp_output(wrong_arity.namespace, output.output_id())
            .expect("verified FCMP++ output key");
        let mut record = wrong_arity
            .commitments
            .view()
            .get(&key)
            .expect("verified FCMP++ output")
            .clone();
        let PrivacyStateItemRecordV1::FcmpVerifiedOutput { output_count, .. } = &mut record else {
            panic!("verified FCMP++ output provenance");
        };
        *output_count = 1;
        wrong_arity.commitments.insert(key, record);
    }
    assert!(
        wrong_arity
            .load()
            .expect_err("coherently truncated FCMP++ output arity must reject")
            .contains("declares 1 outputs but restored 2")
    );

    let mut mixed_root = fcmp_persisted_fixture();
    mixed_root.advance_fcmp(&outputs);
    let (root_key, provenance) = mixed_root
        .roots
        .view()
        .iter()
        .last()
        .map(|(key, provenance)| (*key, *provenance))
        .expect("FCMP++ successor root");
    let PrivacyRootProvenanceV1::ProofManagedPoolSuccessor {
        bootstrap_digest,
        protocol_id,
        nullifier_count,
        output_count,
        admitted_at_height,
        action_index,
        parent_epoch,
        parent_root,
        ..
    } = provenance
    else {
        panic!("FCMP++ successor provenance");
    };
    let forged = PrivacyRootProvenanceV1::proof_managed_pool_successor(
        bootstrap_digest,
        protocol_id,
        PrivacyStatementDigestV1::new(nonzero(0xBF)),
        nullifier_count,
        output_count,
        admitted_at_height,
        action_index,
        parent_epoch,
        parent_root,
    )
    .expect("locally valid mixed FCMP++ root provenance");
    mixed_root.roots.insert(root_key, forged);
    mixed_root.root_heads.insert(
        mixed_root.head_key,
        PrivacyRootHeadRecordV1::new(root_key.epoch(), root_key.root(), forged, None)
            .expect("forged but internally consistent FCMP++ head"),
    );
    assert!(
        mixed_root
            .load()
            .expect_err("FCMP++ root/output batch substitution must reject")
            .contains("canonical output-batch provenance")
    );
}

#[test]
fn proof_managed_root_chain_rejects_cross_origin_gaps_and_forged_anchors() {
    let namespace = fcmp_namespace(0xD1);
    let protocol_id = PrivacyProtocolIdV1::MoneroFcmpPlusPlusV1;
    let role = PrivacyRootRoleV1::OutputSet;
    let bootstrap_digest = PrivacyProofManagedPoolBootstrapDigestV1::new(nonzero(0xD2));
    let roots = [
        PrivacyRootV1::new(nonzero(0xD3)),
        PrivacyRootV1::new(nonzero(0xD4)),
        PrivacyRootV1::new(nonzero(0xD5)),
        PrivacyRootV1::new(nonzero(0xD6)),
    ];
    let statement = |byte| PrivacyStatementDigestV1::new(nonzero(byte));
    let key = |epoch: u64, root: PrivacyRootV1| {
        PrivacyRootKeyV1::new(namespace, role, epoch, root).expect("root key")
    };
    let bootstrap =
        PrivacyRootProvenanceV1::proof_managed_pool_bootstrap(bootstrap_digest, protocol_id, 7)
            .expect("bootstrap provenance");
    let successor = |epoch: u64,
                     parent_root: PrivacyRootV1,
                     digest: PrivacyProofManagedPoolBootstrapDigestV1,
                     protocol: PrivacyProtocolIdV1| {
        PrivacyRootProvenanceV1::proof_managed_pool_successor(
            digest,
            protocol,
            statement(u8::try_from(0xD6_u64 + epoch).expect("small epoch")),
            1,
            1,
            7 + epoch,
            0,
            epoch - 1,
            parent_root,
        )
        .expect("successor provenance")
    };
    let complete = vec![
        (key(1, roots[0]), bootstrap),
        (
            key(2, roots[1]),
            successor(2, roots[0], bootstrap_digest, protocol_id),
        ),
        (
            key(3, roots[2]),
            successor(3, roots[1], bootstrap_digest, protocol_id),
        ),
        (
            key(4, roots[3]),
            successor(4, roots[2], bootstrap_digest, protocol_id),
        ),
    ];
    validate_proof_managed_pool_retained_root_chain_v1(
        namespace,
        bootstrap_digest,
        roots[0],
        4,
        None,
        &complete,
    )
    .expect("complete canonical root chain");

    let anchored = complete[2..].to_vec();
    let anchor = PrivacyRootRetentionAnchorV1::new(2, roots[1]).expect("prefix anchor");
    validate_proof_managed_pool_retained_root_chain_v1(
        namespace,
        bootstrap_digest,
        roots[0],
        2,
        Some(anchor),
        &anchored,
    )
    .expect("exact pruned-prefix chain");

    for (label, initial_root, anchor, history) in [
        (
            "substituted origin root",
            PrivacyRootV1::new(nonzero(0xE1)),
            None,
            complete.clone(),
        ),
        (
            "anchor alongside bootstrap",
            roots[0],
            Some(
                PrivacyRootRetentionAnchorV1::new(1, roots[0])
                    .expect("unexpected bootstrap anchor"),
            ),
            complete.clone(),
        ),
        ("missing pruned anchor", roots[0], None, anchored.clone()),
        (
            "forged pruned anchor",
            roots[0],
            Some(
                PrivacyRootRetentionAnchorV1::new(2, PrivacyRootV1::new(nonzero(0xE2)))
                    .expect("forged anchor"),
            ),
            anchored.clone(),
        ),
    ] {
        assert!(
            validate_proof_managed_pool_retained_root_chain_v1(
                namespace,
                bootstrap_digest,
                initial_root,
                if history.len() == complete.len() {
                    4
                } else {
                    2
                },
                anchor,
                &history,
            )
            .is_err(),
            "{label} must reject"
        );
    }

    let mut forged_parent = complete.clone();
    forged_parent[2].1 = successor(
        3,
        PrivacyRootV1::new(nonzero(0xE3)),
        bootstrap_digest,
        protocol_id,
    );
    assert!(
        validate_proof_managed_pool_retained_root_chain_v1(
            namespace,
            bootstrap_digest,
            roots[0],
            4,
            None,
            &forged_parent,
        )
        .expect_err("forged parent")
        .contains("gap or forged parent")
    );

    let mut cross_origin = complete.clone();
    cross_origin[1].1 = successor(
        2,
        roots[0],
        PrivacyProofManagedPoolBootstrapDigestV1::new(nonzero(0xE4)),
        protocol_id,
    );
    assert!(
        validate_proof_managed_pool_retained_root_chain_v1(
            namespace,
            bootstrap_digest,
            roots[0],
            4,
            None,
            &cross_origin,
        )
        .is_err()
    );

    let mut cross_protocol = complete;
    cross_protocol[1].1 = successor(
        2,
        roots[0],
        bootstrap_digest,
        PrivacyProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
    );
    assert!(
        validate_proof_managed_pool_retained_root_chain_v1(
            namespace,
            bootstrap_digest,
            roots[0],
            4,
            None,
            &cross_protocol,
        )
        .is_err()
    );
}
