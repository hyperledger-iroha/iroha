#[test]
fn zk_ace_policy_loader_rejects_missing_wrong_role_mismatch_and_corruption() {
    let policy_id = zk_ace_policy_id(1);
    let key = PrivacyCommitmentKeyV1::zk_ace_policy(policy_id).expect("policy key");
    let policy = zk_ace_policy_record(policy_id);
    let record = PrivacyStateItemRecordV1::zk_ace_policy_governance(policy.clone(), 7)
        .expect("governance provenance");

    let mut commitments = Storage::<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>::new();
    assert!(
        load_privacy_zk_ace_policy_v1(policy_id, &commitments.view())
            .expect_err("missing policy must reject")
            .contains("not registered")
    );
    commitments.insert(key, record);
    assert_eq!(
        privacy_zk_ace_policy_count_v1(&commitments.view()).expect("bounded policy count"),
        1
    );
    assert_eq!(
        load_privacy_zk_ace_policy_v1(policy_id, &commitments.view())
            .expect("load canonical policy"),
        policy
    );

    let namespace = zk_ams_namespace(20);
    commitments.insert(
        PrivacyCommitmentKeyV1::zk_ams_issuer_policy_record(
            namespace,
            PrivacyZkAmsIssuerPolicyRecordDigestV1::new(nonzero(22)),
        )
        .expect("ZK-AMS issuer-policy key"),
        PrivacyStateItemRecordV1::zk_ams_governance(
            PrivacyZkAmsRegistryBootstrapDigestV1::new(nonzero(23)),
            7,
        )
        .expect("ZK-AMS provenance"),
    );
    assert_eq!(
        privacy_zk_ace_policy_count_v1(&commitments.view())
            .expect("unrelated protocols are not counted"),
        1
    );

    let mut wrong_role = Storage::<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>::new();
    wrong_role.insert(
        key,
        PrivacyStateItemRecordV1::zk_ams_governance(
            PrivacyZkAmsRegistryBootstrapDigestV1::new(nonzero(24)),
            7,
        )
        .expect("valid but wrong-role provenance"),
    );
    assert!(
        load_privacy_zk_ace_policy_v1(policy_id, &wrong_role.view())
            .expect_err("wrong-role value must reject")
            .contains("wrong-role")
    );

    let mismatched_policy_id = zk_ace_policy_id(2);
    let mut mismatched = Storage::<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>::new();
    mismatched.insert(
        key,
        PrivacyStateItemRecordV1::zk_ace_policy_governance(
            zk_ace_policy_record(mismatched_policy_id),
            7,
        )
        .expect("valid mismatched policy record"),
    );
    assert!(
        load_privacy_zk_ace_policy_v1(policy_id, &mismatched.view())
            .expect_err("key/payload mismatch must reject")
            .contains("does not match")
    );

    let mut corrupted_policy = zk_ace_policy_record(policy_id);
    corrupted_policy.record_digest = PrivacyZkAcePolicyRecordDigestV1::new(nonzero(25));
    let mut corrupted = Storage::<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>::new();
    corrupted.insert(
        key,
        PrivacyStateItemRecordV1::ZkAcePolicyGovernance {
            policy: corrupted_policy,
            admitted_at_height: 7,
        },
    );
    assert!(
        load_privacy_zk_ace_policy_v1(policy_id, &corrupted.view())
            .expect_err("self-digest corruption must reject")
            .contains("self-digest mismatch")
    );

    let mut zero_height = Storage::<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>::new();
    zero_height.insert(
        key,
        PrivacyStateItemRecordV1::ZkAcePolicyGovernance {
            policy,
            admitted_at_height: 0,
        },
    );
    assert!(
        load_privacy_zk_ace_policy_v1(policy_id, &zero_height.view())
            .expect_err("zero policy admission height must reject")
            .contains("zero admission height")
    );
}

#[test]
fn zk_ace_policy_count_rejects_state_above_the_closed_global_bound() {
    let template = zk_ace_policy_record(zk_ace_policy_id(1));
    let mut commitments = Storage::<PrivacyCommitmentKeyV1, PrivacyStateItemRecordV1>::new();
    for index in
        1..=u64::try_from(PRIVACY_ZK_ACE_MAX_POLICIES_V1 + 1).expect("policy bound fits u64")
    {
        let policy_id = zk_ace_policy_id(index);
        let mut policy = template.clone();
        policy.policy_id = policy_id;
        policy.record_digest = PrivacyZkAcePolicyRecordDigestV1::new([0; 32]);
        policy.record_digest = policy
            .compute_record_digest()
            .expect("canonical policy digest material");
        commitments.insert(
            PrivacyCommitmentKeyV1::zk_ace_policy(policy_id).expect("policy key"),
            PrivacyStateItemRecordV1::zk_ace_policy_governance(policy, 7)
                .expect("policy provenance"),
        );
    }

    let error = privacy_zk_ace_policy_count_v1(&commitments.view())
        .expect_err("over-cap restored policy state must reject");
    assert!(
        error.contains("policy count exceeds"),
        "unexpected error: {error}"
    );
}

#[test]
fn zk_ace_provenance_rejects_zero_fields_and_cross_role_reuse() {
    let policy_id = zk_ace_policy_id(1);
    let policy = zk_ace_policy_record(policy_id);
    assert!(PrivacyStateItemRecordV1::zk_ace_policy_governance(policy.clone(), 0).is_err());
    let mut corrupted_policy = policy.clone();
    corrupted_policy.record_digest = PrivacyZkAcePolicyRecordDigestV1::new(nonzero(31));
    assert!(PrivacyStateItemRecordV1::zk_ace_policy_governance(corrupted_policy, 7).is_err());

    let record_digest = policy.record_digest;
    let statement_digest = PrivacyStatementDigestV1::new(nonzero(32));
    let valid = PrivacyStateItemRecordV1::zk_ace_verified_authorization(
        policy_id,
        record_digest,
        statement_digest,
        7,
        0,
    )
    .expect("canonical replay provenance");
    valid
        .validate()
        .expect("canonical replay provenance validates");

    assert!(
        PrivacyStateItemRecordV1::zk_ace_verified_authorization(
            PrivacyPolicyIdV1::new([0; 32]),
            record_digest,
            statement_digest,
            7,
            0,
        )
        .is_err()
    );
    assert!(
        PrivacyStateItemRecordV1::zk_ace_verified_authorization(
            policy_id,
            PrivacyZkAcePolicyRecordDigestV1::new([0; 32]),
            statement_digest,
            7,
            0,
        )
        .is_err()
    );
    assert!(
        PrivacyStateItemRecordV1::zk_ace_verified_authorization(
            policy_id,
            record_digest,
            PrivacyStatementDigestV1::new([0; 32]),
            7,
            0,
        )
        .is_err()
    );
    assert!(
        PrivacyStateItemRecordV1::zk_ace_verified_authorization(
            policy_id,
            record_digest,
            statement_digest,
            0,
            0,
        )
        .is_err()
    );

    let registered = BTreeSet::from([policy_id]);
    validate_privacy_zk_ace_replay_binding_v1(&registered, policy_id, &valid)
        .expect("matching replay provenance");
    let wrong_policy = PrivacyStateItemRecordV1::ZkAceVerifiedAuthorization {
        policy_id: zk_ace_policy_id(2),
        policy_record_digest: record_digest,
        statement_digest,
        admitted_at_height: 7,
        action_index: 0,
    };
    assert!(
        validate_privacy_zk_ace_replay_binding_v1(&registered, policy_id, &wrong_policy)
            .expect_err("cross-policy provenance must reject")
            .contains("wrong-role")
    );
    let wrong_role = PrivacyStateItemRecordV1::zk_ace_policy_governance(policy, 7)
        .expect("valid governance record");
    assert!(
        validate_privacy_zk_ace_replay_binding_v1(&registered, policy_id, &wrong_role)
            .expect_err("governance record cannot serve as replay provenance")
            .contains("wrong-role")
    );
    assert!(
        validate_privacy_zk_ace_replay_binding_v1(&BTreeSet::new(), policy_id, &valid,)
            .expect_err("orphan replay marker must reject")
            .contains("missing policy")
    );
    assert_eq!(valid.zk_ace_policy(), None);
}

#[test]
fn identical_key_images_in_distinct_registries_have_distinct_keys() {
    let namespace_a = zk_ams_namespace(20);
    let namespace_b = zk_ams_namespace(21);
    let key_image = PrivacyZkAmsKeyImageV1::new(nonzero(22));
    let key_a = PrivacyNullifierKeyV1::zk_ams_key_image(namespace_a, key_image).expect("valid key");
    let key_b = PrivacyNullifierKeyV1::zk_ams_key_image(namespace_b, key_image).expect("valid key");

    assert_ne!(key_a, key_b);
    assert!(key_a < key_b);
}

#[test]
fn root_order_is_epoch_then_root_within_one_namespace() {
    let namespace = pgc_namespace(20);
    let earlier = PrivacyRootKeyV1::new(
        namespace,
        PrivacyRootRoleV1::PgcAccountState,
        7,
        PrivacyRootV1::new(nonzero(30)),
    )
    .expect("valid root");
    let later = PrivacyRootKeyV1::new(
        namespace,
        PrivacyRootRoleV1::PgcAccountState,
        8,
        PrivacyRootV1::new(nonzero(1)),
    )
    .expect("valid root");
    assert!(earlier < later);
}

#[test]
fn mismatched_protocol_scope_and_root_role_fail_closed() {
    let pgc_namespace = pgc_namespace(20);
    let invalid_namespace = PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::IrohaIvmPrivateNoteStarkV1,
        pgc_namespace.scope(),
    );
    assert!(invalid_namespace.validate().is_err());
    assert!(
        PrivacyRootKeyV1::new(
            pgc_namespace,
            PrivacyRootRoleV1::ProgramState,
            1,
            PrivacyRootV1::new(nonzero(1)),
        )
        .is_err()
    );

    let vega_namespace = vega_namespace();
    assert!(vega_namespace.validate().is_ok());
    for role in [
        PrivacyRootRoleV1::PgcAccountState,
        PrivacyRootRoleV1::AccountRegistry,
        PrivacyRootRoleV1::Revocation,
        PrivacyRootRoleV1::CertificateAuthorityMembership,
        PrivacyRootRoleV1::NoteCommitmentAnchor,
        PrivacyRootRoleV1::OutputSet,
        PrivacyRootRoleV1::ProgramState,
    ] {
        let role = match role {
            PrivacyRootRoleV1::PgcAccountState
            | PrivacyRootRoleV1::AccountRegistry
            | PrivacyRootRoleV1::Revocation
            | PrivacyRootRoleV1::CertificateAuthorityMembership
            | PrivacyRootRoleV1::NoteCommitmentAnchor
            | PrivacyRootRoleV1::OutputSet
            | PrivacyRootRoleV1::ProgramState => role,
        };
        assert!(
            PrivacyRootKeyV1::new(vega_namespace, role, 1, PrivacyRootV1::new(nonzero(2)),)
                .is_err(),
            "Vega Figure 9 has no canonical root role, but {role:?} was accepted"
        );
        assert!(
            PrivacyRootHeadKeyV1::new(vega_namespace, role).is_err(),
            "Vega Figure 9 has no canonical root-head role, but {role:?} was accepted"
        );
    }
}

#[test]
fn storage_key_json_roundtrip_and_malformed_inputs_reject() {
    let namespace = zk_ams_namespace(20);
    let key = PrivacyNullifierKeyV1::zk_ams_key_image(
        namespace,
        PrivacyZkAmsKeyImageV1::new(nonzero(0xAB)),
    )
    .expect("valid key");
    let mut json_string = String::new();
    key.encode_json_key(&mut json_string);
    let encoded = norito::json::from_json::<String>(&json_string).expect("JSON string");
    assert_eq!(
        PrivacyNullifierKeyV1::decode_json_key(&encoded).expect("decode key"),
        key
    );
    assert!(PrivacyNullifierKeyV1::decode_json_key("not-hex").is_err());
    assert!(PrivacyNullifierKeyV1::decode_json_key("").is_err());
    assert!(
        PrivacyNullifierKeyV1::decode_json_key(&encoded.to_ascii_lowercase()).is_err(),
        "lowercase aliases must not decode to the same consensus key"
    );
    let mut mixed_case = encoded.clone();
    let letter = mixed_case
        .find(|character: char| character.is_ascii_hexdigit() && character.is_ascii_alphabetic())
        .expect("fixture encoding contains hexadecimal letters");
    let lowercase_letter = mixed_case[letter..=letter].to_ascii_lowercase();
    mixed_case.replace_range(letter..=letter, &lowercase_letter);
    assert!(PrivacyNullifierKeyV1::decode_json_key(&mixed_case).is_err());
    assert!(PrivacyNullifierKeyV1::decode_json_key(&format!(" {encoded}")).is_err());
    assert!(PrivacyNullifierKeyV1::decode_json_key(&format!("{encoded} ")).is_err());
    assert!(PrivacyNullifierKeyV1::decode_json_key(&encoded[..encoded.len() - 1]).is_err());

    let mut trailing_bytes = hex::decode(&encoded).expect("canonical hex");
    trailing_bytes.push(0);
    let trailing = hex::encode_upper(trailing_bytes);
    assert!(
        PrivacyNullifierKeyV1::decode_json_key(&trailing).is_err(),
        "trailing Norito bytes must not alias a canonical storage key"
    );
}

#[test]
fn zk_x509_governance_lineages_are_append_only_terminal_and_role_typed() {
    let trust_anchor_id = PrivacyIssuerIdV1::new(nonzero(41));
    let policy_id = PrivacyPolicyIdV1::new(nonzero(42));
    let mut commitments = Storage::new();
    let anchor_origin = x509_trust_anchor_record(
        trust_anchor_id,
        1,
        51,
        None,
        PrivacyZkX509RecordLifecycleV1::Active,
    );
    let policy_origin = x509_certificate_policy_record(
        trust_anchor_id,
        policy_id,
        1,
        52,
        vec![0, 3],
        None,
        PrivacyZkX509RecordLifecycleV1::Active,
    );
    insert_x509_trust_anchor(&mut commitments, anchor_origin, 10);
    insert_x509_certificate_policy(&mut commitments, policy_origin.clone(), 11);
    assert_eq!(
        privacy_zk_x509_governance_record_counts_v1(&commitments.view()).expect("valid origins"),
        (1, 1)
    );

    let anchor_rotation = x509_trust_anchor_record(
        trust_anchor_id,
        2,
        53,
        Some(anchor_origin.record_digest),
        PrivacyZkX509RecordLifecycleV1::Active,
    );
    let policy_rotation = x509_certificate_policy_record(
        trust_anchor_id,
        policy_id,
        2,
        54,
        vec![0, 2, 3],
        Some(policy_origin.record_digest),
        PrivacyZkX509RecordLifecycleV1::Active,
    );
    insert_x509_trust_anchor(&mut commitments, anchor_rotation, 12);
    insert_x509_certificate_policy(&mut commitments, policy_rotation.clone(), 13);
    assert_eq!(
        load_privacy_zk_x509_trust_anchor_v1(trust_anchor_id, &commitments.view())
            .expect("current trust anchor"),
        anchor_rotation
    );
    assert_eq!(
        load_privacy_zk_x509_certificate_policy_v1(trust_anchor_id, policy_id, &commitments.view())
            .expect("current certificate policy"),
        policy_rotation
    );

    let anchor_revoked = x509_trust_anchor_record(
        trust_anchor_id,
        3,
        53,
        Some(anchor_rotation.record_digest),
        PrivacyZkX509RecordLifecycleV1::Revoked,
    );
    let policy_revoked = x509_certificate_policy_record(
        trust_anchor_id,
        policy_id,
        3,
        54,
        vec![0, 2, 3],
        Some(policy_rotation.record_digest),
        PrivacyZkX509RecordLifecycleV1::Revoked,
    );
    insert_x509_trust_anchor(&mut commitments, anchor_revoked, 14);
    insert_x509_certificate_policy(&mut commitments, policy_revoked.clone(), 15);
    privacy_zk_x509_governance_record_counts_v1(&commitments.view())
        .expect("canonical terminal revisions");

    let after_terminal = x509_trust_anchor_record(
        trust_anchor_id,
        4,
        55,
        Some(anchor_revoked.record_digest),
        PrivacyZkX509RecordLifecycleV1::Active,
    );
    insert_x509_trust_anchor(&mut commitments, after_terminal, 16);
    assert!(
        privacy_zk_x509_governance_record_counts_v1(&commitments.view())
            .expect_err("terminal lineage cannot advance")
            .contains("not active")
    );

    let mut gap = Storage::new();
    insert_x509_trust_anchor(&mut gap, anchor_origin, 10);
    let skipped = x509_trust_anchor_record(
        trust_anchor_id,
        3,
        56,
        Some(anchor_origin.record_digest),
        PrivacyZkX509RecordLifecycleV1::Active,
    );
    insert_x509_trust_anchor(&mut gap, skipped, 11);
    assert!(
        privacy_zk_x509_governance_record_counts_v1(&gap.view())
            .expect_err("skipped epoch must reject")
            .contains("must be 2")
    );

    let mut wrong_role = Storage::new();
    let anchor_key = PrivacyCommitmentKeyV1::zk_x509_trust_anchor_revision(trust_anchor_id, 1)
        .expect("anchor key");
    wrong_role.insert(
        anchor_key,
        PrivacyStateItemRecordV1::zk_x509_certificate_policy_governance(policy_origin, 10)
            .expect("policy state record"),
    );
    assert!(
        privacy_zk_x509_governance_record_counts_v1(&wrong_role.view())
            .expect_err("cross-role record must reject")
            .contains("wrong-role")
    );
}

#[test]
fn zk_x509_revision_caps_accept_cap_and_reject_cap_plus_one() {
    let trust_anchor_id = PrivacyIssuerIdV1::new(nonzero(61));
    let mut lineage = Storage::new();
    let mut current = x509_trust_anchor_record(
        trust_anchor_id,
        1,
        1,
        None,
        PrivacyZkX509RecordLifecycleV1::Active,
    );
    insert_x509_trust_anchor(&mut lineage, current, 1);
    for epoch in 2..=u64::try_from(ZK_X509_MAX_RECORD_REVISIONS_PER_LINEAGE_V1)
        .expect("lineage cap fits u64")
    {
        let next = x509_trust_anchor_record(
            trust_anchor_id,
            epoch,
            u8::try_from(epoch).expect("lineage test epoch fits u8"),
            Some(current.record_digest),
            PrivacyZkX509RecordLifecycleV1::Active,
        );
        insert_x509_trust_anchor(&mut lineage, next, epoch);
        current = next;
    }
    assert_eq!(
        privacy_zk_x509_governance_record_counts_v1(&lineage.view()).expect("exact lineage cap"),
        (ZK_X509_MAX_RECORD_REVISIONS_PER_LINEAGE_V1, 0)
    );
    let over_cap_epoch =
        u64::try_from(ZK_X509_MAX_RECORD_REVISIONS_PER_LINEAGE_V1).expect("cap fits u64") + 1;
    let over_cap = x509_trust_anchor_record(
        trust_anchor_id,
        over_cap_epoch,
        u8::try_from(over_cap_epoch).expect("cap+1 fits u8"),
        Some(current.record_digest),
        PrivacyZkX509RecordLifecycleV1::Active,
    );
    insert_x509_trust_anchor(&mut lineage, over_cap, over_cap_epoch);
    assert!(
        privacy_zk_x509_governance_record_counts_v1(&lineage.view())
            .expect_err("lineage cap+1 must reject")
            .contains("exceeds 64 revisions")
    );

    let mut anchors = Storage::new();
    for index in 1..=ZK_X509_MAX_TRUST_ANCHOR_RECORDS_V1 {
        let index = u64::try_from(index).expect("global anchor index fits u64");
        let id = PrivacyIssuerIdV1::new(indexed_nonzero(0xA1, index));
        let record = PrivacyZkX509TrustAnchorRecordV1::new(
            id,
            1,
            PrivacyX509TrustStoreDigestV1::new(nonzero(71)),
            PrivacyRootV1::new(nonzero(72)),
            1,
            None,
            PrivacyZkX509RecordLifecycleV1::Active,
        )
        .expect("global-cap anchor");
        insert_x509_trust_anchor(&mut anchors, record, 1);
    }
    assert_eq!(
        privacy_zk_x509_governance_record_counts_v1(&anchors.view())
            .expect("exact global anchor cap"),
        (ZK_X509_MAX_TRUST_ANCHOR_RECORDS_V1, 0)
    );
    let over_index = u64::try_from(ZK_X509_MAX_TRUST_ANCHOR_RECORDS_V1).expect("cap fits u64") + 1;
    let over_id = PrivacyIssuerIdV1::new(indexed_nonzero(0xA1, over_index));
    let over_record = PrivacyZkX509TrustAnchorRecordV1::new(
        over_id,
        1,
        PrivacyX509TrustStoreDigestV1::new(nonzero(71)),
        PrivacyRootV1::new(nonzero(72)),
        1,
        None,
        PrivacyZkX509RecordLifecycleV1::Active,
    )
    .expect("cap+1 anchor");
    insert_x509_trust_anchor(&mut anchors, over_record, 1);
    assert!(
        privacy_zk_x509_governance_record_counts_v1(&anchors.view())
            .expect_err("global anchor cap+1 must reject")
            .contains("exceeds 4096")
    );

    let policy_anchor_id = PrivacyIssuerIdV1::new(nonzero(72));
    let mut policies = Storage::new();
    insert_x509_trust_anchor(
        &mut policies,
        x509_trust_anchor_record(
            policy_anchor_id,
            1,
            73,
            None,
            PrivacyZkX509RecordLifecycleV1::Active,
        ),
        1,
    );
    for index in 1..=ZK_X509_MAX_CERTIFICATE_POLICY_RECORDS_V1 {
        let index = u64::try_from(index).expect("global policy index fits u64");
        let policy_id = PrivacyPolicyIdV1::new(indexed_nonzero(0xB1, index));
        let record = x509_certificate_policy_record(
            policy_anchor_id,
            policy_id,
            1,
            74,
            vec![0, 3],
            None,
            PrivacyZkX509RecordLifecycleV1::Active,
        );
        insert_x509_certificate_policy(&mut policies, record, 1);
    }
    assert_eq!(
        privacy_zk_x509_governance_record_counts_v1(&policies.view())
            .expect("exact global policy cap"),
        (1, ZK_X509_MAX_CERTIFICATE_POLICY_RECORDS_V1)
    );
    let over_index =
        u64::try_from(ZK_X509_MAX_CERTIFICATE_POLICY_RECORDS_V1).expect("cap fits u64") + 1;
    let over_policy = x509_certificate_policy_record(
        policy_anchor_id,
        PrivacyPolicyIdV1::new(indexed_nonzero(0xB1, over_index)),
        1,
        74,
        vec![0, 3],
        None,
        PrivacyZkX509RecordLifecycleV1::Active,
    );
    insert_x509_certificate_policy(&mut policies, over_policy, 1);
    assert!(
        privacy_zk_x509_governance_record_counts_v1(&policies.view())
            .expect_err("global policy cap+1 must reject")
            .contains("exceeds 4096")
    );
}

#[test]
fn zk_x509_authoritative_roots_bind_exact_revisions_without_activation() {
    let trust_anchor_id = PrivacyIssuerIdV1::new(nonzero(41));
    let policy_id = PrivacyPolicyIdV1::new(nonzero(42));
    let namespace = x509_namespace();
    let anchor_origin = x509_trust_anchor_record(
        trust_anchor_id,
        1,
        81,
        None,
        PrivacyZkX509RecordLifecycleV1::Active,
    );
    let policy_origin = x509_certificate_policy_record(
        trust_anchor_id,
        policy_id,
        1,
        82,
        vec![0, 3],
        None,
        PrivacyZkX509RecordLifecycleV1::Active,
    );
    let crl_origin = x509_crl_record(
        trust_anchor_id,
        policy_id,
        1,
        1,
        84,
        None,
        PrivacyZkX509RecordLifecycleV1::Active,
    );
    let mut commitments = Storage::new();
    insert_x509_trust_anchor(&mut commitments, anchor_origin, 10);
    insert_x509_certificate_policy(&mut commitments, policy_origin.clone(), 11);
    insert_x509_crl(&mut commitments, crl_origin, 12);
    let mut roots = Storage::new();
    let mut root_heads = Storage::new();
    let ca_key = x509_root_key(PrivacyRootRoleV1::CertificateAuthorityMembership, 1, 82);
    let ca_provenance = x509_root_provenance(ca_key, anchor_origin, 12);
    roots.insert(ca_key, ca_provenance);
    root_heads.insert(
        PrivacyRootHeadKeyV1::new(
            ca_key.namespace(),
            PrivacyRootRoleV1::CertificateAuthorityMembership,
        )
        .expect("root-head key"),
        PrivacyRootHeadRecordV1::new(1, ca_key.root(), ca_provenance, None).expect("root head"),
    );
    let snapshot = load_privacy_zk_x509_authoritative_state_v1(
        trust_anchor_id,
        policy_id,
        8,
        &commitments.view(),
        &roots.view(),
        &root_heads.view(),
    )
    .expect("complete authoritative snapshot");
    assert_eq!(snapshot.namespace(), namespace);
    assert_eq!(snapshot.trust_anchor(), anchor_origin);
    assert_eq!(snapshot.certificate_policy(), &policy_origin);

    let statement = IrohaZkX509StarkP256StatementV1 {
        context: PrivacyStatementContextV1 {
            chain_id: ChainId::from("x509-authoritative-state-test"),
            action_index: 0,
            transaction_intent_digest: PrivacyTransactionIntentDigestV1::new(nonzero(91)),
            parameter_id: PrivacyParameterIdV1::new(nonzero(92)),
            parameter_digest: PrivacyParameterDigestV1::new(nonzero(93)),
            verifier_digest: PrivacyVerifierDigestV1::new(nonzero(94)),
            statement_schema_digest: PrivacyStatementSchemaDigestV1::new(nonzero(95)),
            engine_manifest_digest: PrivacyEngineManifestDigestV1::new(nonzero(96)),
        },
        trust_anchor_id,
        certificate_policy_id: policy_id,
        trust_anchor_record_digest: anchor_origin.record_digest,
        trust_anchor_record_epoch: anchor_origin.record_epoch,
        certificate_policy_record_digest: policy_origin.record_digest,
        certificate_policy_record_epoch: policy_origin.record_epoch,
        crl_record_digest: crl_origin.record_digest,
        crl_record_epoch: crl_origin.record_epoch,
        subject_public_key_digest: PrivacyCertificateKeyDigestV1::new(nonzero(97)),
        ca_membership_root: snapshot.ca_membership_root(),
        ca_membership_root_epoch: snapshot.ca_membership_root_epoch(),
        key_usage: policy_origin.required_key_usage,
        extended_key_usages: policy_origin.required_extended_key_usages.clone(),
        disclosed_attributes: policy_origin
            .required_disclosed_attribute_indices
            .iter()
            .map(|index| PrivacyZkX509DisclosedAttributeV1 {
                index: *index,
                attribute_digest: PrivacyAttributeDigestV1::new(indexed_nonzero(
                    0xD1,
                    u64::from(*index) + 1,
                )),
            })
            .collect(),
        presentation_not_before_unix_seconds: 1_750_000_000,
        presentation_not_after_unix_seconds: 1_750_000_200,
        wallet_account: account(33),
        wallet_challenge: PrivacyChallengeV1::new(nonzero(98)),
        certificate_nullifier: PrivacyNullifierV1::new(nonzero(99)),
    };
    let limits = PrivacyConsensusLimitsV1::taira_default();
    validate_privacy_zk_x509_statement_state_v1(&statement, &snapshot, 1_750_000_100_000, &limits)
        .expect("exact authoritative statement");
    for trusted_block_timestamp_ms in [1_750_000_000_000, 1_750_000_200_999] {
        validate_privacy_zk_x509_statement_state_v1(
            &statement,
            &snapshot,
            trusted_block_timestamp_ms,
            &limits,
        )
        .expect("both inclusive presentation-window boundaries are admitted");
    }
    for trusted_block_timestamp_ms in [1_749_999_999_999, 1_750_000_201_000] {
        assert!(
            validate_privacy_zk_x509_statement_state_v1(
                &statement,
                &snapshot,
                trusted_block_timestamp_ms,
                &limits,
            )
            .expect_err("a block outside the presentation window must reject")
            .contains("block timestamp")
        );
    }

    let assert_statement_rejected =
        |label: &str, mutate: fn(&mut IrohaZkX509StarkP256StatementV1)| {
            let mut candidate = statement.clone();
            mutate(&mut candidate);
            assert!(
                validate_privacy_zk_x509_statement_state_v1(
                    &candidate,
                    &snapshot,
                    1_750_000_100_000,
                    &limits,
                )
                .is_err(),
                "{label} must fail closed"
            );
        };
    assert_statement_rejected("substituted trust-anchor id", |candidate| {
        candidate.trust_anchor_id = PrivacyIssuerIdV1::new(nonzero(100));
    });
    assert_statement_rejected("stale trust-anchor digest", |candidate| {
        candidate.trust_anchor_record_digest =
            PrivacyZkX509TrustAnchorRecordDigestV1::new(nonzero(101));
    });
    assert_statement_rejected("stale certificate-policy epoch", |candidate| {
        candidate.certificate_policy_record_epoch += 1;
    });
    assert_statement_rejected("substituted CA root", |candidate| {
        candidate.ca_membership_root = PrivacyRootV1::new(nonzero(102));
    });
    assert_statement_rejected("weakened key usage", |candidate| {
        candidate.key_usage.digital_signature = false.into();
    });
    assert_statement_rejected("substituted EKU policy", |candidate| {
        candidate.extended_key_usages = vec![PrivacyX509ExtendedKeyUsageV1::DocumentSigning];
    });
    assert_statement_rejected("omitted required disclosure", |candidate| {
        candidate.disclosed_attributes.pop();
    });
    assert_statement_rejected("extra disclosure", |candidate| {
        candidate.disclosed_attributes.insert(
            1,
            PrivacyZkX509DisclosedAttributeV1 {
                index: 1,
                attribute_digest: PrivacyAttributeDigestV1::new(nonzero(103)),
            },
        );
    });
    assert_statement_rejected("presentation starts before CRL thisUpdate", |candidate| {
        candidate.presentation_not_before_unix_seconds = 1_749_999_900;
        candidate.presentation_not_after_unix_seconds = 1_750_000_200;
    });
    assert_statement_rejected("presentation exceeds maximum CRL age", |candidate| {
        candidate.presentation_not_before_unix_seconds = 1_749_999_902;
        candidate.presentation_not_after_unix_seconds = 1_750_000_202;
    });
    let mut exact_crl_age_boundary = statement.clone();
    exact_crl_age_boundary.presentation_not_before_unix_seconds = 1_749_999_902;
    exact_crl_age_boundary.presentation_not_after_unix_seconds = 1_750_000_201;
    validate_privacy_zk_x509_statement_state_v1(
        &exact_crl_age_boundary,
        &snapshot,
        1_750_000_100_000,
        &limits,
    )
    .expect("the exact 300-second CRL freshness boundary is admitted");

    let activations = Storage::new();
    let pgc_accounts = Storage::new();
    let pgc_pool_invariants = Storage::new();
    let nullifiers = Storage::new();
    validate_privacy_persisted_state_v1(
        &PrivacyConsensusPolicyV1::taira_default(),
        &activations.view(),
        &pgc_accounts.view(),
        &pgc_pool_invariants.view(),
        &nullifiers.view(),
        &commitments.view(),
        &roots.view(),
        &root_heads.view(),
    )
    .expect("pre-activation X.509 governance state is durable");

    let anchor_rotation = x509_trust_anchor_record(
        trust_anchor_id,
        2,
        85,
        Some(anchor_origin.record_digest),
        PrivacyZkX509RecordLifecycleV1::Active,
    );
    insert_x509_trust_anchor(&mut commitments, anchor_rotation, 13);
    assert!(
        validate_privacy_persisted_state_v1(
            &PrivacyConsensusPolicyV1::taira_default(),
            &activations.view(),
            &pgc_accounts.view(),
            &pgc_pool_invariants.view(),
            &nullifiers.view(),
            &commitments.view(),
            &roots.view(),
            &root_heads.view(),
        )
        .expect_err("record/root updates must be atomic")
        .contains("stale")
    );
    let ca_key = x509_root_key(PrivacyRootRoleV1::CertificateAuthorityMembership, 2, 86);
    let ca_provenance = x509_root_provenance(ca_key, anchor_rotation, 14);
    roots.insert(ca_key, ca_provenance);
    root_heads.insert(
        PrivacyRootHeadKeyV1::new(
            ca_key.namespace(),
            PrivacyRootRoleV1::CertificateAuthorityMembership,
        )
        .expect("CA root-head key"),
        PrivacyRootHeadRecordV1::new(2, ca_key.root(), ca_provenance, None)
            .expect("CA successor head"),
    );
    let crl_rotation = x509_crl_record(
        trust_anchor_id,
        policy_id,
        2,
        2,
        87,
        Some(crl_origin.record_digest),
        PrivacyZkX509RecordLifecycleV1::Active,
    );
    insert_x509_crl(&mut commitments, crl_rotation, 14);
    validate_privacy_persisted_state_v1(
        &PrivacyConsensusPolicyV1::taira_default(),
        &activations.view(),
        &pgc_accounts.view(),
        &pgc_pool_invariants.view(),
        &nullifiers.view(),
        &commitments.view(),
        &roots.view(),
        &root_heads.view(),
    )
    .expect("complete signed-CRL rotation restores valid state without a secondary root");
    load_privacy_zk_x509_authoritative_state_v1(
        trust_anchor_id,
        policy_id,
        8,
        &commitments.view(),
        &roots.view(),
        &root_heads.view(),
    )
    .expect("refreshed CA root and signed CRL restore authoritative state");

    let ca_head_key = PrivacyRootHeadKeyV1::new(
        ca_key.namespace(),
        PrivacyRootRoleV1::CertificateAuthorityMembership,
    )
    .expect("CA head key");
    let generic = PrivacyRootProvenanceV1::governance(
        PrivacyRootPublicationV1 {
            namespace: ca_key.namespace(),
            role: ca_key.role(),
            epoch: ca_key.epoch(),
            root: ca_key.root(),
        }
        .digest()
        .expect("publication digest"),
        14,
    )
    .expect("generic governance provenance");
    roots.insert(ca_key, generic);
    root_heads.insert(
        ca_head_key,
        PrivacyRootHeadRecordV1::new(2, ca_key.root(), generic, None).expect("generic head"),
    );
    assert!(
        load_privacy_zk_x509_authoritative_state_v1(
            trust_anchor_id,
            policy_id,
            8,
            &commitments.view(),
            &roots.view(),
            &root_heads.view(),
        )
        .expect_err("generic provenance cannot impersonate X.509 governance")
        .contains("non-X.509 provenance")
    );
}

#[test]
fn compiled_limits_keep_bounded_root_history() {
    assert_eq!(
        PrivacyConsensusLimitsV1::taira_default().retained_root_count,
        2_048
    );
}

#[test]
fn root_history_prunes_independently_per_namespace() {
    let mut roots = Storage::new();
    let record = root_provenance();
    let independent_namespace = pgc_namespace(0xE1);
    for epoch in 1..=2_048 {
        let root_byte = (epoch % 251 + 1) as u8;
        roots.insert(
            x509_root_key(
                PrivacyRootRoleV1::CertificateAuthorityMembership,
                epoch,
                root_byte,
            ),
            record,
        );
        roots.insert(
            PrivacyRootKeyV1::new(
                independent_namespace,
                PrivacyRootRoleV1::PgcAccountState,
                epoch,
                PrivacyRootV1::new(nonzero(root_byte)),
            )
            .expect("independent root key"),
            record,
        );
    }

    let added = x509_root_key(PrivacyRootRoleV1::CertificateAuthorityMembership, 2_049, 43);
    let removals =
        plan_privacy_root_history_update_v1(&roots.view(), &[added], 2_048).expect("valid plan");

    assert_eq!(
        removals,
        vec![x509_root_key(
            PrivacyRootRoleV1::CertificateAuthorityMembership,
            1,
            2
        )]
    );
    assert!(
        roots
            .view()
            .get(
                &PrivacyRootKeyV1::new(
                    independent_namespace,
                    PrivacyRootRoleV1::PgcAccountState,
                    1,
                    PrivacyRootV1::new(nonzero(2)),
                )
                .expect("independent root key")
            )
            .is_some(),
        "planning one namespace must not prune another namespace"
    );
}

#[test]
fn root_history_rejects_replays_epoch_conflicts_and_stale_epochs() {
    let mut roots = Storage::new();
    roots.insert(
        x509_root_key(PrivacyRootRoleV1::CertificateAuthorityMembership, 7, 70),
        root_provenance(),
    );

    let exact_replay = x509_root_key(PrivacyRootRoleV1::CertificateAuthorityMembership, 7, 70);
    assert!(matches!(
        plan_privacy_root_history_update_v1(&roots.view(), &[exact_replay], 8),
        Err(PrivacyRootHistoryErrorV1::ExistingRoot { key }) if key == exact_replay
    ));

    assert!(matches!(
        plan_privacy_root_history_update_v1(
            &roots.view(),
            &[x509_root_key(
                PrivacyRootRoleV1::CertificateAuthorityMembership,
                7,
                71,
            )],
            8,
        ),
        Err(PrivacyRootHistoryErrorV1::EpochConflict { epoch: 7, .. })
    ));

    assert!(matches!(
        plan_privacy_root_history_update_v1(
            &roots.view(),
            &[x509_root_key(
                PrivacyRootRoleV1::CertificateAuthorityMembership,
                6,
                60,
            )],
            8,
        ),
        Err(PrivacyRootHistoryErrorV1::NonMonotonicEpoch {
            latest_epoch: 7,
            added_epoch: 6,
            ..
        })
    ));
}

#[test]
fn root_history_rejects_duplicate_and_over_capacity_effects() {
    let roots = Storage::new();
    let duplicate = x509_root_key(PrivacyRootRoleV1::CertificateAuthorityMembership, 1, 10);
    assert!(matches!(
        plan_privacy_root_history_update_v1(&roots.view(), &[duplicate, duplicate], 8),
        Err(PrivacyRootHistoryErrorV1::DuplicateAddedRoot { key }) if key == duplicate
    ));

    let additions = [
        x509_root_key(PrivacyRootRoleV1::CertificateAuthorityMembership, 1, 10),
        x509_root_key(PrivacyRootRoleV1::CertificateAuthorityMembership, 2, 20),
        x509_root_key(PrivacyRootRoleV1::CertificateAuthorityMembership, 3, 30),
    ];
    assert!(matches!(
        plan_privacy_root_history_update_v1(&roots.view(), &additions, 2),
        Err(PrivacyRootHistoryErrorV1::AddedRootsExceedRetention { count: 3, max: 2 })
    ));
}
