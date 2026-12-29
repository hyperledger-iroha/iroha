#[test]
fn output_membership_local_carrier_enforces_operation_shape_and_exact_commitments() {
    use iroha_core::zk::kagemusha_v2::KagemushaOutputMembershipOperationV4 as Operation;

    let initial_root = [0x11; 32];
    let intermediate_root = [0x12; 32];
    let final_root = [0x13; 32];
    let recipient = output_membership_leaf_v4(7, initial_root, final_root);
    let change = output_membership_leaf_v4(8, intermediate_root, final_root);
    let split = KagemushaOutputMembershipPathsV4 {
        initial_root,
        final_root,
        recipient: Some(recipient.clone()),
        change: Some(change.clone()),
        dummy_leaf_index: 9,
        dummy_path: output_membership_path_v4(9, final_root),
    };
    let witness = split
        .to_core_witness(Operation::Split, Some([0x21; 32]), Some([0x22; 32]))
        .expect("exact split output paths");
    assert_eq!(witness.recipient.expect("recipient").commitment, [0x21; 32]);
    assert_eq!(witness.change.expect("change").commitment, [0x22; 32]);

    assert!(
        split
            .to_core_witness(Operation::Split, Some([0x21; 32]), None)
            .is_err(),
        "caller cannot omit a commitment while retaining change paths"
    );
    assert!(
        split
            .to_core_witness(Operation::Init, Some([0x21; 32]), None)
            .is_err(),
        "split paths cannot be reinterpreted as initialization"
    );

    let mut scrubbed = split.clone();
    scrubbed.zeroize();
    assert_eq!(scrubbed.initial_root, [0; 32]);
    assert_eq!(scrubbed.final_root, [0; 32]);
    assert_eq!(scrubbed.dummy_leaf_index, 0);
    assert!(
        scrubbed
            .dummy_path
            .siblings
            .iter()
            .flatten()
            .all(|byte| *byte == 0)
    );
    assert!(
        scrubbed
            .dummy_path
            .directions
            .iter()
            .all(|direction| *direction == 0)
    );
    assert_eq!(scrubbed.dummy_path.root, [0; 32]);
    for leaf in [scrubbed.recipient.as_ref(), scrubbed.change.as_ref()]
        .into_iter()
        .flatten()
    {
        assert_eq!(leaf.leaf_index, 0);
        assert!(
            leaf.update_path
                .siblings
                .iter()
                .flatten()
                .all(|byte| *byte == 0)
        );
        assert!(
            leaf.update_path
                .directions
                .iter()
                .all(|direction| *direction == 0)
        );
        assert_eq!(leaf.update_path.root, [0; 32]);
        assert!(
            leaf.membership_path
                .siblings
                .iter()
                .flatten()
                .all(|byte| *byte == 0)
        );
        assert!(
            leaf.membership_path
                .directions
                .iter()
                .all(|direction| *direction == 0)
        );
        assert_eq!(leaf.membership_path.root, [0; 32]);
    }

    let init = KagemushaOutputMembershipPathsV4 {
        initial_root,
        final_root,
        recipient: Some(recipient),
        change: None,
        dummy_leaf_index: 8,
        dummy_path: output_membership_path_v4(8, final_root),
    };
    init.to_core_witness(Operation::Init, Some([0x23; 32]), None)
        .expect("exact init output paths");

    let redemption = KagemushaOutputMembershipPathsV4 {
        initial_root,
        final_root,
        recipient: None,
        change: Some(output_membership_leaf_v4(7, initial_root, final_root)),
        dummy_leaf_index: 8,
        dummy_path: output_membership_path_v4(8, final_root),
    };
    redemption
        .to_core_witness(Operation::RedemptionChange, None, Some([0x24; 32]))
        .expect("exact redemption-change paths");
}

#[test]
fn output_membership_local_carrier_rejects_index_and_root_substitution() {
    use iroha_core::zk::kagemusha_v2::KagemushaOutputMembershipOperationV4 as Operation;

    let initial_root = [0x11; 32];
    let final_root = [0x13; 32];
    let valid = KagemushaOutputMembershipPathsV4 {
        initial_root,
        final_root,
        recipient: Some(output_membership_leaf_v4(7, initial_root, final_root)),
        change: None,
        dummy_leaf_index: 8,
        dummy_path: output_membership_path_v4(8, final_root),
    };

    let mut wrong_direction = valid.clone();
    wrong_direction
        .recipient
        .as_mut()
        .expect("recipient")
        .membership_path
        .directions[0] ^= 1;
    assert!(
        wrong_direction
            .to_core_witness(Operation::Init, Some([0x21; 32]), None)
            .is_err()
    );

    let mut stale_membership_root = valid.clone();
    stale_membership_root
        .recipient
        .as_mut()
        .expect("recipient")
        .membership_path
        .root = initial_root;
    assert!(
        stale_membership_root
            .to_core_witness(Operation::Init, Some([0x21; 32]), None)
            .is_err()
    );

    let mut reused_dummy = valid;
    reused_dummy.dummy_leaf_index = 7;
    reused_dummy.dummy_path = output_membership_path_v4(7, final_root);
    assert!(
        reused_dummy
            .to_core_witness(Operation::Init, Some([0x21; 32]), None)
            .is_err()
    );

    let skipped_dummy = KagemushaOutputMembershipPathsV4 {
        initial_root,
        final_root,
        recipient: Some(output_membership_leaf_v4(7, initial_root, final_root)),
        change: None,
        dummy_leaf_index: 9,
        dummy_path: output_membership_path_v4(9, final_root),
    };
    assert!(
        skipped_dummy
            .to_core_witness(Operation::Init, Some([0x21; 32]), None)
            .is_err(),
        "a valid empty path cannot skip the exact output frontier"
    );

    let skipped_change = KagemushaOutputMembershipPathsV4 {
        initial_root,
        final_root,
        recipient: Some(output_membership_leaf_v4(7, initial_root, final_root)),
        change: Some(output_membership_leaf_v4(9, [0x12; 32], final_root)),
        dummy_leaf_index: 10,
        dummy_path: output_membership_path_v4(10, final_root),
    };
    assert!(
        skipped_change
            .to_core_witness(Operation::Split, Some([0x21; 32]), Some([0x22; 32]),)
            .is_err(),
        "change must immediately follow the recipient output"
    );
}

#[test]
fn kagemusha_topup_shield_v4_rejects_noncanonical_local_archive() {
    let error = kagemusha_topup_shield_build_unsigned_from_archive_v4(b"not-an-archive")
        .expect_err("ABI-21 must reject a non-canonical local top-up archive");
    assert_eq!(error.code(), ERR_KAGEMUSHA_PROVE);
}

#[test]
fn bridge_abi_version_advertises_sorafs_order_id_derivation() {
    assert_eq!(unsafe { connect_norito_bridge_abi_version() }, 21);
}

#[test]
fn recursive_spend_v4_capabilities_reject_null_outputs_and_clear_available_state() {
    let mut out_len: c_ulong = 777;
    let missing_pointer_rc = unsafe {
        connect_norito_kagemusha_recursive_spend_capabilities_v4(ptr::null_mut(), &mut out_len)
    };
    assert_eq!(missing_pointer_rc, ERR_NULL_PTR);
    assert_eq!(out_len, 0);

    let mut out_ptr: *mut c_uchar = ptr::dangling_mut::<c_uchar>();
    let missing_length_rc = unsafe {
        connect_norito_kagemusha_recursive_spend_capabilities_v4(&mut out_ptr, ptr::null_mut())
    };
    assert_eq!(missing_length_rc, ERR_NULL_PTR);
    assert!(out_ptr.is_null());

    let both_missing_rc = unsafe {
        connect_norito_kagemusha_recursive_spend_capabilities_v4(ptr::null_mut(), ptr::null_mut())
    };
    assert_eq!(both_missing_rc, ERR_NULL_PTR);
}

#[test]
fn topup_finality_v4_rejects_null_and_malformed_archives() {
    let null_rc = unsafe {
        connect_norito_kagemusha_topup_finality_verify_v4(
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
        )
    };
    assert_eq!(null_rc, ERR_NULL_PTR);

    let malformed = [0xA5_u8];
    let expected_manifest_sha256 = [0x5A_u8; 32];
    let malformed_rc = unsafe {
        connect_norito_kagemusha_topup_finality_verify_v4(
            malformed.as_ptr(),
            malformed.len() as c_ulong,
            malformed.as_ptr(),
            malformed.len() as c_ulong,
            malformed.as_ptr(),
            malformed.len() as c_ulong,
            malformed.as_ptr(),
            malformed.len() as c_ulong,
            expected_manifest_sha256.as_ptr(),
            expected_manifest_sha256.len() as c_ulong,
        )
    };
    assert_eq!(malformed_rc, ERR_KAGEMUSHA_PROVE);
}

#[test]
fn recursive_spend_topup_provenance_boundaries_reject_malformed_archives() {
    let malformed = [0xA5_u8];
    let mut out_ptr: *mut c_uchar = ptr::dangling_mut::<c_uchar>();
    let mut out_len: c_ulong = 777;
    let build_rc = unsafe {
        connect_norito_kagemusha_recursive_spend_topup_provenance_build_v4(
            malformed.as_ptr(),
            malformed.len() as c_ulong,
            malformed.as_ptr(),
            malformed.len() as c_ulong,
            malformed.as_ptr(),
            malformed.len() as c_ulong,
            malformed.as_ptr(),
            malformed.len() as c_ulong,
            1,
            &mut out_ptr,
            &mut out_len,
        )
    };
    assert_eq!(build_rc, ERR_KAGEMUSHA_PROVE);
    assert!(out_ptr.is_null());
    assert_eq!(out_len, 0);

    out_ptr = ptr::dangling_mut::<c_uchar>();
    out_len = 777;
    let validate_rc = unsafe {
        connect_norito_kagemusha_recursive_spend_topup_provenance_validate_v4(
            malformed.as_ptr(),
            malformed.len() as c_ulong,
            malformed.as_ptr(),
            malformed.len() as c_ulong,
            1,
            &mut out_ptr,
            &mut out_len,
        )
    };
    assert_eq!(validate_rc, ERR_KAGEMUSHA_PROVE);
    assert!(out_ptr.is_null());
    assert_eq!(out_len, 0);
}

#[test]
fn recursive_spend_v4_provenance_is_verified_before_any_append_proof() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let append = source
        .split_once("fn execute_kagemusha_recursive_spend_append_v4(")
        .expect("V4 append executor")
        .1
        .split_once("fn execute_kagemusha_recursive_spend_redeem_v4(")
        .expect("end of V4 append executor")
        .0;
    let merge = append
        .find("let topup_provenance = local.merged_topup_provenance()?")
        .expect("canonical provenance merge");
    let verify = append
        .find("verify_kagemusha_topup_provenance_against_installed_v4(")
        .expect("installed-release provenance verification");
    let transfer = append
        .find("let transfer_proof = build_confidential_transfer_proof_v2_with_paths(")
        .expect("confidential transfer proof construction");
    let recursive = append
        .find(".prove_append_v4(")
        .expect("recursive append proof construction");
    assert!(merge < verify);
    assert!(verify < transfer);
    assert!(verify < recursive);

    for symbol in [
        "connect_norito_kagemusha_recursive_spend_topup_provenance_build_v4",
        "connect_norito_kagemusha_recursive_spend_topup_provenance_validate_v4",
        "Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeBuildTopUpProvenanceV4",
        "Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeValidateTopUpProvenanceV4",
        "Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeBuildTopUpProvenanceV4",
        "Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeValidateTopUpProvenanceV4",
    ] {
        assert!(
            source.contains(symbol),
            "missing V4 provenance boundary: {symbol}"
        );
    }
}

#[test]
fn recursive_spend_v4_frontier_jni_boundaries_cover_both_client_namespaces() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    for symbol in [
        "connect_norito_kagemusha_output_membership_frontier_build_v4",
        "connect_norito_kagemusha_output_membership_paths_derive_v4",
        "connect_norito_kagemusha_recursive_spend_branch_validate_v4",
        "Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeBuildOutputMembershipFrontierV4",
        "Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeDeriveOutputMembershipPathsV4",
        "Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativeValidateSpendableBranchV4",
        "Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeBuildOutputMembershipFrontierV4",
        "Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeDeriveOutputMembershipPathsV4",
        "Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativeValidateSpendableBranchV4",
    ] {
        assert!(
            source.contains(symbol),
            "missing V4 frontier boundary: {symbol}"
        );
    }
}

#[test]
fn recursive_spend_v4_redeem_jni_contract_binds_topup_provenance_in_both_namespaces() {
    fn assert_ordered(haystack: &str, labels: &[&str], context: &str) {
        let mut offset = 0;
        for label in labels {
            let relative = haystack[offset..]
                .find(label)
                .unwrap_or_else(|| panic!("{context} is missing `{label}`"));
            offset += relative + label.len();
        }
    }

    let kotlin = include_str!(
        "../../../../../kotlin/core-jvm/src/main/java/org/hyperledger/iroha/sdk/offline/KagemushaRecursiveSpendProver.kt"
    );
    let kotlin_builder = kotlin
        .split_once("fun buildRedeemRequestV4(")
        .expect("Kotlin V4 redeem builder")
        .1
        .split_once("fun prepareAcknowledgement(")
        .expect("end of Kotlin V4 redeem builder")
        .0;
    assert_ordered(
        kotlin_builder,
        &[
            "nativeBuildRedeemRequestV4(",
            "bundleArchive",
            "topUpProvenanceArchive",
            "openingArchive",
        ],
        "Kotlin V4 redeem JNI call",
    );
    assert!(
        kotlin_builder.contains("SecretArchiveWiper.wipe(topUpProvenanceArchive)"),
        "Kotlin must erase the transient provenance archive"
    );
    let kotlin_declaration = kotlin
        .split_once("external fun nativeBuildRedeemRequestV4(")
        .expect("Kotlin V4 redeem native declaration")
        .1
        .split_once("): ByteArray")
        .expect("end of Kotlin V4 redeem native declaration")
        .0;
    assert_ordered(
        kotlin_declaration,
        &["bundle:", "topUpProvenance:", "opening:"],
        "Kotlin V4 redeem native declaration",
    );

    let java = include_str!(
        "../../../../../java/iroha_android/src/main/java/org/hyperledger/iroha/android/offline/KagemushaRecursiveSpendProver.java"
    );
    let java_builder = java
        .split_once("RedeemRequestV4 buildRedeemRequestV4(")
        .expect("Java V4 redeem builder")
        .1
        .split_once("AcknowledgementPreparation prepareAcknowledgement(")
        .expect("end of Java V4 redeem builder")
        .0;
    assert_ordered(
        java_builder,
        &[
            "nativeBuildRedeemRequestV4(",
            "bundleArchive",
            "topUpProvenanceArchive",
            "openingArchive",
        ],
        "Java V4 redeem JNI call",
    );
    assert!(
        java_builder.contains("SecretArchiveWiper.wipe(topUpProvenanceArchive)"),
        "Java must erase the transient provenance archive"
    );
    let java_declaration = java
        .split_once("native byte[] nativeBuildRedeemRequestV4(")
        .expect("Java V4 redeem native declaration")
        .1
        .split_once(");")
        .expect("end of Java V4 redeem native declaration")
        .0;
    assert_ordered(
        java_declaration,
        &["byte[] bundle", "byte[] topUpProvenance", "byte[] opening"],
        "Java V4 redeem native declaration",
    );
}

#[test]
fn recipient_output_derivation_binds_typed_opening_and_never_exports_spend_key() {
    let asset = sample_asset(sample_account(61));
    let request = KagemushaRecipientOutputDerivationRequestV2 {
        chain_id: "kagemusha-recipient-output".parse().expect("chain id"),
        asset: asset.definition().clone(),
        amount: KagemushaScaledAmountV2::new(625, 2).expect("scaled amount"),
        request_id: [0x41; 32],
    };
    let request_archive = norito::to_bytes(&request).expect("derivation request");
    let opening = KagemushaNoteOpeningV2 {
        spend_key: [0x72; 32],
        rho: [0x73; 32],
        diversifier: confidential_v2::derive_confidential_diversifier_v2(
            b"typed-recipient-opening",
        ),
    };
    let opening_archive = norito::to_bytes(&opening).expect("typed note opening");
    let first = kagemusha_recipient_output_derive_v2(&request_archive, &opening_archive)
        .expect("derive receiver output");
    let second = kagemusha_recipient_output_derive_v2(&request_archive, &opening_archive)
        .expect("repeat receiver output");
    assert_eq!(first, second);
    first
        .validate_for_request(&request)
        .expect("result binds request");
    let material: KagemushaRecipientOutputProverMaterialV2 =
        norito::decode_from_bytes(&first.sender_output_prover_material)
            .expect("typed prover material");
    assert_eq!(material.amount, request.amount.atomic_units);
    assert_eq!(material.rho, opening.rho);
    assert_eq!(
        material.owner_tag,
        confidential_v2::derive_confidential_owner_tag_v2_with_diversifier(
            &opening.spend_key,
            opening.diversifier,
        )
        .expect("owner tag")
    );
    assert!(
        !first
            .sender_output_prover_material
            .windows(opening.spend_key.len())
            .any(|window| window == opening.spend_key)
    );
    assert!(
        !first
            .sender_output_prover_material
            .windows(opening.diversifier.len())
            .any(|window| window == opening.diversifier)
    );
    let public_result_archive = norito::to_bytes(&first).expect("encode public derivation result");
    for forbidden in [opening.spend_key, opening.diversifier] {
        assert!(
            !public_result_archive
                .windows(forbidden.len())
                .any(|window| window == forbidden),
            "public derivation result must not export the local opening"
        );
    }

    let mut changed_request = request.clone();
    changed_request.request_id = [0x42; 32];
    let changed = kagemusha_recipient_output_derive_v2(
        &norito::to_bytes(&changed_request).expect("changed request"),
        &opening_archive,
    )
    .expect("changed derivation");
    assert_eq!(
        first.recipient_output, changed.recipient_output,
        "the signed request binds request_id; the note commitment binds the supplied opening"
    );

    let mut changed_opening = opening.clone();
    changed_opening.rho[0] ^= 1;
    let changed = kagemusha_recipient_output_derive_v2(
        &request_archive,
        &norito::to_bytes(&changed_opening).expect("changed opening"),
    )
    .expect("changed opening derives a different note");
    assert_ne!(first.recipient_output, changed.recipient_output);

    for field in ["spend_key", "rho", "diversifier"] {
        let mut invalid = opening.clone();
        match field {
            "spend_key" => invalid.spend_key = [0; 32],
            "rho" => invalid.rho = [0; 32],
            "diversifier" => invalid.diversifier = [0; 32],
            _ => unreachable!(),
        }
        let archive = norito::to_bytes(&invalid).expect("invalid opening fixture");
        assert!(
            kagemusha_recipient_output_derive_v2(&request_archive, &archive).is_err(),
            "zero {field} must fail closed"
        );
    }

    let mut extended_opening = opening_archive.clone();
    extended_opening.push(0);
    let invalid_openings = [
        opening_archive[..opening_archive.len() - 1].to_vec(),
        extended_opening,
        vec![0; opening_archive.len()],
    ];
    for invalid_opening in invalid_openings {
        let mut output = std::ptr::NonNull::<c_uchar>::dangling().as_ptr();
        let mut output_len = 99;
        assert_eq!(
            unsafe {
                connect_norito_kagemusha_recipient_output_derive_v2(
                    request_archive.as_ptr(),
                    request_archive.len() as c_ulong,
                    invalid_opening.as_ptr(),
                    invalid_opening.len() as c_ulong,
                    &mut output,
                    &mut output_len,
                )
            },
            ERR_KAGEMUSHA_PROVE
        );
        assert!(output.is_null());
        assert_eq!(output_len, 0);
    }
}

#[test]
fn redemption_change_opening_is_exact_input_bound_and_uses_native_default_diversifier() {
    let chain_id: ChainId = "kagemusha-redemption-change".parse().expect("chain id");
    let asset = sample_asset(sample_account(62)).definition().clone();
    let input_opening = KagemushaNoteOpeningV2 {
        spend_key: [0x81; 32],
        rho: [0x82; 32],
        diversifier: confidential_v2::derive_confidential_diversifier_v2(
            b"redemption-change-input",
        ),
    };
    let input_amount = KagemushaScaledAmountV2::new(1_000, 2).expect("input amount");
    let change_amount = KagemushaScaledAmountV2::new(375, 2).expect("change amount");
    let input_note =
        derive_kagemusha_owned_note_v2(&chain_id, &asset, input_amount, &input_opening)
            .expect("input note");

    let first = derive_kagemusha_redemption_change_opening_v4(
        &chain_id,
        &asset,
        &input_note,
        &input_opening,
        change_amount,
        &[0x83; 32],
        &[0x84; 32],
    )
    .expect("first change opening");
    let repeated = derive_kagemusha_redemption_change_opening_v4(
        &chain_id,
        &asset,
        &input_note,
        &input_opening,
        change_amount,
        &[0x83; 32],
        &[0x84; 32],
    )
    .expect("repeated change opening");
    assert_eq!(first.opening.rho, repeated.opening.rho);
    assert_eq!(first.output, repeated.output);
    assert_eq!(
        first.opening.diversifier,
        confidential_v2::default_confidential_diversifier_v2()
    );
    assert_eq!(first.opening.spend_key, input_opening.spend_key);
    assert_eq!(first.output.amount, change_amount);
    assert_eq!(
        first.opening.rho,
        [
            121, 115, 41, 194, 188, 140, 137, 170, 159, 118, 154, 213, 233, 246, 73, 123, 104, 148,
            196, 107, 224, 137, 190, 34, 74, 115, 7, 159, 47, 52, 39, 44,
        ],
        "fixed keyed-BLAKE3 vector must be updated only for an intentional wire/KDF change"
    );
    assert_eq!(
        first.output,
        derive_kagemusha_owned_note_v2(&chain_id, &asset, change_amount, &first.opening)
            .expect("projected change note")
    );

    let different_operation = derive_kagemusha_redemption_change_opening_v4(
        &chain_id,
        &asset,
        &input_note,
        &input_opening,
        change_amount,
        &[0x85; 32],
        &[0x84; 32],
    )
    .expect("operation-bound change opening");
    let different_entropy = derive_kagemusha_redemption_change_opening_v4(
        &chain_id,
        &asset,
        &input_note,
        &input_opening,
        change_amount,
        &[0x83; 32],
        &[0x86; 32],
    )
    .expect("entropy-bound change opening");
    let different_amount = derive_kagemusha_redemption_change_opening_v4(
        &chain_id,
        &asset,
        &input_note,
        &input_opening,
        KagemushaScaledAmountV2::new(374, 2).expect("different change amount"),
        &[0x83; 32],
        &[0x84; 32],
    )
    .expect("amount-bound change opening");
    assert_ne!(first.opening.rho, different_operation.opening.rho);
    assert_ne!(first.opening.rho, different_entropy.opening.rho);
    assert_ne!(first.opening.rho, different_amount.opening.rho);

    let wrong_opening = KagemushaNoteOpeningV2 {
        spend_key: input_opening.spend_key,
        rho: [0x87; 32],
        diversifier: input_opening.diversifier,
    };
    assert!(
        derive_kagemusha_redemption_change_opening_v4(
            &chain_id,
            &asset,
            &input_note,
            &wrong_opening,
            change_amount,
            &[0x83; 32],
            &[0x84; 32],
        )
        .is_err()
    );
    assert!(
        derive_kagemusha_redemption_change_opening_v4(
            &chain_id,
            &asset,
            &input_note,
            &input_opening,
            input_amount,
            &[0x83; 32],
            &[0x84; 32],
        )
        .is_err()
    );
    for (operation_id, entropy) in [
        ([0; 32], [0x84; 32]),
        ([0x83; 32], [0; 32]),
        ([0x83; 32], [0x83; 32]),
    ] {
        assert!(
            derive_kagemusha_redemption_change_opening_v4(
                &chain_id,
                &asset,
                &input_note,
                &input_opening,
                change_amount,
                &operation_id,
                &entropy,
            )
            .is_err()
        );
    }
}

fn assert_redemption_change_prepare_rejected(
    request: &KagemushaRecursiveSpendRedemptionChangePrepareRequestV4,
) {
    let archive = Zeroizing::new(norito::to_bytes(request).expect("encode invalid request"));
    assert_redemption_change_archive_rejected(&archive);
}

fn assert_redemption_change_archive_rejected(archive: &[u8]) {
    let mut out_ptr = std::ptr::NonNull::<c_uchar>::dangling().as_ptr();
    let mut out_len = 77;
    let status = unsafe {
        connect_norito_kagemusha_recursive_spend_redemption_change_prepare_v4(
            archive.as_ptr(),
            archive.len() as c_ulong,
            &mut out_ptr,
            &mut out_len,
        )
    };
    assert_eq!(status, ERR_KAGEMUSHA_PROVE);
    assert!(out_ptr.is_null());
    assert_eq!(out_len, 0);
}

type KagemushaSecretArchiveTransformV4 =
    unsafe extern "C" fn(*const c_uchar, c_ulong, *mut *mut c_uchar, *mut c_ulong) -> c_int;

fn call_kagemusha_secret_archive_transform_v4(
    transform: KagemushaSecretArchiveTransformV4,
    archive: &[u8],
    max_result_bytes: usize,
) -> Zeroizing<Vec<u8>> {
    let mut out_ptr = std::ptr::null_mut();
    let mut out_len = 0;
    let status = unsafe {
        transform(
            archive.as_ptr(),
            archive.len() as c_ulong,
            &mut out_ptr,
            &mut out_len,
        )
    };
    assert_eq!(status, 0);
    assert!(!out_ptr.is_null());
    assert!((out_len as usize) <= max_result_bytes);
    let result =
        Zeroizing::new(unsafe { slice::from_raw_parts(out_ptr, out_len as usize).to_vec() });
    unsafe { connect_norito_kagemusha_secret_free_buffer(out_ptr) };
    result
}

#[test]
fn redemption_change_prepare_c_ffi_roundtrips_canonical_full_bundle_request() {
    let request = redemption_change_prepare_request_v4();
    let expected = prepare_kagemusha_redemption_change_opening_v4(
        &request.bundle,
        &request.input_opening,
        request.change_amount,
        &request.operation_id,
        &request.entropy,
    )
    .expect("prepare expected result");
    let request_archive = Zeroizing::new(norito::to_bytes(&request).expect("encode request"));
    let result_archive = call_kagemusha_secret_archive_transform_v4(
        connect_norito_kagemusha_recursive_spend_redemption_change_prepare_v4,
        request_archive.as_slice(),
        KAGEMUSHA_RECURSIVE_SPEND_REDEMPTION_CHANGE_PREPARE_RESULT_MAX_BYTES_V4,
    );

    let result = decode_canonical_kagemusha_archive::<
        KagemushaRecursiveSpendRedemptionChangePrepareResultV4,
    >(result_archive.as_slice())
    .expect("decode canonical result");
    result.validate().expect("validate canonical result");
    assert!(result == expected);
    assert_eq!(result.version, 4);
    assert_eq!(result.output.chain_id, request.bundle.statement.chain_id);
    assert_eq!(result.output.asset, request.bundle.statement.asset);
    assert_eq!(result.output.amount, request.change_amount);
}

#[test]
fn redemption_change_prepare_c_ffi_rejects_malformed_full_binding_and_amounts() {
    let request = redemption_change_prepare_request_v4();

    let mut malformed_bundle = request.clone();
    malformed_bundle
        .bundle
        .recursive_proof
        .public_statement_digest[0] ^= 1;
    assert!(malformed_bundle.bundle.validate_public_binding().is_err());
    assert_redemption_change_prepare_rejected(&malformed_bundle);

    let mut zero_operation = request.clone();
    zero_operation.operation_id = [0; 32];
    assert_redemption_change_prepare_rejected(&zero_operation);

    let mut zero_entropy = request.clone();
    zero_entropy.entropy = [0; 32];
    assert_redemption_change_prepare_rejected(&zero_entropy);

    let mut equal_identifiers = request.clone();
    equal_identifiers.entropy = equal_identifiers.operation_id;
    assert_redemption_change_prepare_rejected(&equal_identifiers);

    let mut wrong_scale = request.clone();
    wrong_scale.change_amount = KagemushaScaledAmountV2::new(375, 3).expect("scaled amount");
    assert_redemption_change_prepare_rejected(&wrong_scale);

    let mut equal_amount = request.clone();
    equal_amount.change_amount = request.bundle.statement.current_note.amount;
    assert_redemption_change_prepare_rejected(&equal_amount);

    let mut greater_amount = request.clone();
    greater_amount.change_amount = KagemushaScaledAmountV2::new(1_001, 2).expect("amount");
    assert_redemption_change_prepare_rejected(&greater_amount);
}

#[test]
fn redemption_change_prepare_c_ffi_rejects_noncanonical_input_and_clears_outputs() {
    let request = redemption_change_prepare_request_v4();
    let mut archive = Zeroizing::new(norito::to_bytes(&request).expect("encode request"));
    archive.push(0);
    assert_redemption_change_archive_rejected(&archive);

    let mut missing_len_output = std::ptr::NonNull::<c_uchar>::dangling().as_ptr();
    let status = unsafe {
        connect_norito_kagemusha_recursive_spend_redemption_change_prepare_v4(
            archive.as_ptr(),
            archive.len() as c_ulong,
            &mut missing_len_output,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(status, ERR_NULL_PTR);
    assert!(missing_len_output.is_null());
}

#[test]
fn peer_split_change_is_value_conserving_input_bound_and_domain_separated() {
    let base = redemption_change_prepare_request_v4();
    let recipient = peer_split_recipient_request_v4(
        &base.bundle,
        KagemushaScaledAmountV2::new(625, 2).expect("payment"),
        0xb1,
    );
    let prepared = prepare_kagemusha_peer_split_change_opening_v4(
        std::slice::from_ref(&base.bundle),
        std::slice::from_ref(&base.input_opening),
        &recipient,
        base.change_amount,
        &base.operation_id,
        &base.entropy,
    )
    .expect("one-input peer-split change");
    prepared.validate().expect("valid peer-split result");
    assert_eq!(prepared.output.amount, base.change_amount);
    assert_ne!(prepared.opening.spend_key, base.input_opening.spend_key);
    assert_ne!(prepared.opening.rho, base.input_opening.rho);
    assert_ne!(
        KAGEMUSHA_PEER_SPLIT_CHANGE_OPENING_DERIVATION_DOMAIN_V4,
        KAGEMUSHA_REDEMPTION_CHANGE_OPENING_DERIVATION_DOMAIN_V4,
    );
    let redemption = prepare_kagemusha_redemption_change_opening_v4(
        &base.bundle,
        &base.input_opening,
        base.change_amount,
        &base.operation_id,
        &base.entropy,
    )
    .expect("redemption-domain comparison");
    assert_ne!(prepared.opening.spend_key, redemption.opening.spend_key);
    assert_ne!(prepared.opening.rho, redemption.opening.rho);

    let different_entropy = prepare_kagemusha_peer_split_change_opening_v4(
        std::slice::from_ref(&base.bundle),
        std::slice::from_ref(&base.input_opening),
        &recipient,
        base.change_amount,
        &base.operation_id,
        &[0xbe; 32],
    )
    .expect("entropy-bound peer change");
    assert_ne!(prepared.opening, different_entropy.opening);

    let wrong_opening = KagemushaNoteOpeningV2 {
        spend_key: base.input_opening.spend_key,
        rho: [0xbf; 32],
        diversifier: base.input_opening.diversifier,
    };
    assert!(
        prepare_kagemusha_peer_split_change_opening_v4(
            std::slice::from_ref(&base.bundle),
            std::slice::from_ref(&wrong_opening),
            &recipient,
            base.change_amount,
            &base.operation_id,
            &base.entropy,
        )
        .is_err()
    );
    let wrong_value = peer_split_recipient_request_v4(
        &base.bundle,
        KagemushaScaledAmountV2::new(624, 2).expect("wrong payment"),
        0xb2,
    );
    assert!(
        prepare_kagemusha_peer_split_change_opening_v4(
            std::slice::from_ref(&base.bundle),
            std::slice::from_ref(&base.input_opening),
            &wrong_value,
            base.change_amount,
            &base.operation_id,
            &base.entropy,
        )
        .is_err()
    );
}

#[test]
fn peer_split_change_accepts_two_distinct_ordered_inputs_and_rejects_duplicates() {
    let base = redemption_change_prepare_request_v4();
    let (second_bundle, second_opening) =
        second_peer_split_input_v4(&base.bundle, base.input_opening.spend_key);
    let bundles = vec![base.bundle.clone(), second_bundle];
    let openings = vec![base.input_opening.clone(), second_opening];
    let recipient = peer_split_recipient_request_v4(
        &base.bundle,
        KagemushaScaledAmountV2::new(1_025, 2).expect("two-input payment"),
        0xc1,
    );
    prepare_kagemusha_peer_split_change_opening_v4(
        &bundles,
        &openings,
        &recipient,
        base.change_amount,
        &base.operation_id,
        &base.entropy,
    )
    .expect("two distinct ordered inputs");

    let mut mismatched_spend_key = base.input_opening.spend_key;
    mismatched_spend_key[0] ^= 0xff;
    let (mismatched_bundle, mismatched_opening) =
        second_peer_split_input_v4(&base.bundle, mismatched_spend_key);
    assert!(
        prepare_kagemusha_peer_split_change_opening_v4(
            &[base.bundle.clone(), mismatched_bundle],
            &[base.input_opening.clone(), mismatched_opening],
            &recipient,
            base.change_amount,
            &base.operation_id,
            &base.entropy,
        )
        .is_err(),
        "one append proof cannot authorize inputs owned by different spend keys"
    );

    let duplicate_bundles = vec![base.bundle.clone(), base.bundle.clone()];
    let duplicate_openings = vec![base.input_opening.clone(), base.input_opening.clone()];
    assert!(
        prepare_kagemusha_peer_split_change_opening_v4(
            &duplicate_bundles,
            &duplicate_openings,
            &recipient,
            base.change_amount,
            &base.operation_id,
            &base.entropy,
        )
        .is_err()
    );
}

#[test]
fn peer_split_change_c_ffi_returns_secret_owned_canonical_result() {
    let base = redemption_change_prepare_request_v4();
    let recipient = peer_split_recipient_request_v4(
        &base.bundle,
        KagemushaScaledAmountV2::new(625, 2).expect("payment"),
        0xd1,
    );
    let request = KagemushaRecursiveSpendPeerSplitChangePrepareRequestV4 {
        version: KAGEMUSHA_RECURSIVE_SPEND_PEER_SPLIT_CHANGE_PREPARE_VERSION_V4,
        bundles: vec![base.bundle.clone()],
        input_openings: vec![base.input_opening.clone()],
        recipient_request: recipient,
        change_amount: base.change_amount,
        operation_id: base.operation_id,
        entropy: base.entropy,
    };
    let request_archive = Zeroizing::new(norito::to_bytes(&request).expect("encode request"));
    let result_archive = call_kagemusha_secret_archive_transform_v4(
        connect_norito_kagemusha_recursive_spend_peer_split_change_prepare_v4,
        request_archive.as_slice(),
        KAGEMUSHA_RECURSIVE_SPEND_PEER_SPLIT_CHANGE_PREPARE_RESULT_MAX_BYTES_V4,
    );
    let result = decode_canonical_kagemusha_archive::<
        KagemushaRecursiveSpendPeerSplitChangePrepareResultV4,
    >(result_archive.as_slice())
    .expect("canonical peer-split result");
    result.validate().expect("valid peer-split result");
    assert_eq!(result.output.amount, request.change_amount);
}

#[test]
fn kagemusha_secret_allocator_zeroizes_payload_and_hidden_header() {
    let payload = b"kagemusha-redemption-change-secret-result";
    let mut out_ptr = std::ptr::null_mut();
    let mut out_len = 0;
    unsafe {
        write_kagemusha_secret_bytes(&mut out_ptr, &mut out_len, payload)
            .expect("secret output allocation");
    }
    assert!(!out_ptr.is_null());
    assert_eq!(out_len as usize, payload.len());

    let header = unsafe { kagemusha_secret_buffer_header_from_payload(out_ptr) };
    unsafe {
        assert_eq!((*header).magic, KAGEMUSHA_SECRET_BUFFER_HEADER_MAGIC);
        assert_eq!((*header).len, payload.len());
        assert_eq!((*header).len_complement, !payload.len());
    }
    unsafe {
        (*header).magic ^= 1;
    }
    unsafe { connect_norito_kagemusha_secret_free_buffer(out_ptr) };
    assert_eq!(
        unsafe { slice::from_raw_parts(out_ptr, payload.len()) },
        payload
    );
    unsafe {
        (*header).magic = KAGEMUSHA_SECRET_BUFFER_HEADER_MAGIC;
        (*header).len = payload.len() + 1;
    }
    unsafe { connect_norito_kagemusha_secret_free_buffer(out_ptr) };
    assert_eq!(
        unsafe { slice::from_raw_parts(out_ptr, payload.len()) },
        payload
    );
    unsafe {
        (*header).len = payload.len();
    }

    let base = unsafe { clear_kagemusha_secret_allocated_buffer(out_ptr) }
        .expect("valid secret allocation header");
    let zeroed_payload = unsafe { slice::from_raw_parts(out_ptr, payload.len()) };
    assert!(zeroed_payload.iter().all(|byte| *byte == 0));
    let zeroed_header =
        unsafe { slice::from_raw_parts(header.cast::<u8>(), KAGEMUSHA_SECRET_BUFFER_HEADER_BYTES) };
    assert!(zeroed_header.iter().all(|byte| *byte == 0));
    unsafe { free(base as *mut _) };

    unsafe { connect_norito_kagemusha_secret_free_buffer(std::ptr::null_mut()) };

    let oversized =
        vec![0x41; KAGEMUSHA_RECURSIVE_SPEND_REDEMPTION_CHANGE_PREPARE_RESULT_MAX_BYTES_V4 + 1];
    let mut rejected_ptr = std::ptr::NonNull::<c_uchar>::dangling().as_ptr();
    let mut rejected_len = 18;
    assert!(matches!(
        unsafe { write_kagemusha_secret_bytes(&mut rejected_ptr, &mut rejected_len, &oversized) },
        Err(BridgeError::KagemushaProve)
    ));
    assert!(rejected_ptr.is_null());
    assert_eq!(rejected_len, 0);
}

#[test]
fn redemption_change_c_header_declares_secret_allocator_contract() {
    let header = BRIDGE_HEADER_FOR_TESTS;
    for declaration in [
        "connect_norito_kagemusha_recursive_spend_redemption_change_prepare_v4(",
        "connect_norito_kagemusha_secret_free_buffer(uint8_t* ptr)",
        "KagemushaRecursiveSpendRedemptionChangePrepareRequestV4",
        "KagemushaRecursiveSpendRedemptionChangePrepareResultV4",
    ] {
        assert!(
            header.contains(declaration),
            "missing C header contract: {declaration}"
        );
    }
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let prepare = source
            .split_once(
                "pub unsafe extern \"C\" fn connect_norito_kagemusha_recursive_spend_redemption_change_prepare_v4",
            )
            .expect("prepare export")
            .1
            .split_once("pub unsafe extern \"C\" fn connect_norito_kagemusha_receiver_key_reference_v2")
            .expect("end of prepare export")
            .0;
    assert!(prepare.contains("write_kagemusha_secret_bytes"));
    assert!(!prepare.contains("write_kagemusha_archive_bridge"));
    assert!(!prepare.contains("connect_norito_free"));
}

#[test]
fn redemption_change_preparation_jni_covers_both_sdk_namespaces() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    for symbol in [
        "Java_org_hyperledger_iroha_sdk_offline_KagemushaRecursiveSpendProver_nativePrepareRedemptionChangeV4",
        "Java_org_hyperledger_iroha_android_offline_KagemushaRecursiveSpendProver_nativePrepareRedemptionChangeV4",
    ] {
        assert!(
            source.contains(symbol),
            "missing redemption-change JNI: {symbol}"
        );
    }
    let native = source
        .rsplit_once("fn java_native_kagemusha_prepare_redemption_change_v4(")
        .expect("redemption-change JNI helper")
        .1
        .split_once("fn java_native_kagemusha_create_recipient_request_v2(")
        .expect("end of redemption-change JNI helper")
        .0;
    assert!(native.contains("java_kagemusha_decode_sensitive_archive::<KagemushaNoteOpeningV2>"));
    assert!(
        native.contains("java_kagemusha_fixed32_sensitive(env, &operation_id, \"operationId\")")
    );
    assert!(native.contains("java_kagemusha_fixed32_sensitive(env, &entropy, \"entropy\")"));
    let kotlin = include_str!(
        "../../../../../kotlin/core-jvm/src/main/java/org/hyperledger/iroha/sdk/offline/KagemushaRecursiveSpendProver.kt"
    );
    let java = include_str!(
        "../../../../../java/iroha_android/src/main/java/org/hyperledger/iroha/android/offline/KagemushaRecursiveSpendProver.java"
    );
    for sdk in [kotlin, java] {
        assert!(sdk.contains("prepareRedemptionChangeV4("));
        assert!(sdk.contains("nativePrepareRedemptionChangeV4("));
    }
}

#[test]
fn kagemusha_jni_secret_staging_is_zeroized() {
    let mut fields = vec![vec![0x11; 32], vec![0x22; 96], vec![0x33; 7]];
    zeroize_java_kagemusha_result_fields(&mut fields);
    assert!(
        fields
            .iter()
            .all(|field| field.iter().all(|byte| *byte == 0))
    );

    let source = BRIDGE_SOURCE_FOR_TESTS;
    let jni_source = source
        .split_once("fn java_native_kagemusha_prepare_recipient_request_v2(")
        .expect("Kagemusha JNI helper region")
        .1;
    let opening_helper = source
        .split_once("fn java_kagemusha_note_opening_v2(")
        .expect("sensitive opening helper")
        .1
        .split_once("fn java_kagemusha_amount(")
        .expect("end of sensitive opening helper")
        .0;
    for field in ["spendKey", "rho", "diversifier"] {
        assert!(
            opening_helper.contains(&format!(
                "java_kagemusha_fixed32_sensitive(env, {field_snake}, \"{field}\")",
                field_snake = match field {
                    "spendKey" => "spend_key",
                    "rho" => "rho",
                    "diversifier" => "diversifier",
                    _ => unreachable!(),
                }
            )),
            "opening field does not use sensitive fixed32 staging: {field}"
        );
    }
    assert!(
        jni_source
            .contains("decode_canonical_kagemusha_sensitive_archive::<KagemushaNoteOpeningV2>")
    );
    assert!(
        jni_source.contains(
            "java_kagemusha_decode_sensitive_archive::<KagemushaNoteMembershipWitnessV2>"
        )
    );
    assert!(
        jni_source
            .matches("java_kagemusha_decode_sensitive_archive::<")
            .count()
            >= 6,
        "secret JNI archives must use the canonical sensitive decoder"
    );
    assert!(
        jni_source
            .matches("java_kagemusha_secret_byte_arrays(env, &mut fields)")
            .count()
            >= 4,
        "secret JNI result staging must be wiped after Java copies are created"
    );
}

#[test]
fn branch_claim_path_overlap_is_symmetric_and_allows_siblings() {
    use iroha_data_model::offline::{
        KagemushaRecursiveSpendBranchClaimV2 as Claim,
        KagemushaRecursiveSpendBranchV2::{Change, Recipient},
    };

    let root = Claim::root([0x11; 32]).expect("root claim");
    let recipient = root.child(Recipient, [0x22; 32]).expect("recipient child");
    let change = root.child(Change, [0x22; 32]).expect("change child");

    for (left, right) in [(&root, &root), (&root, &recipient), (&recipient, &root)] {
        assert!(kagemusha_branch_claims_conflict_v2(left, right).expect("valid claims"));
    }
    assert!(
        !kagemusha_branch_claims_conflict_v2(&recipient, &change).expect("consistent siblings")
    );
    assert!(
        !kagemusha_branch_claims_conflict_v2(&change, &recipient)
            .expect("consistent siblings in reverse")
    );

    let alternate_change = root
        .child(Change, [0x33; 32])
        .expect("alternative-history child");
    assert!(
        kagemusha_branch_claims_conflict_v2(&recipient, &alternate_change)
            .expect("alternative-history sibling")
    );
    assert!(
        kagemusha_branch_claims_conflict_v2(&alternate_change, &recipient)
            .expect("alternative-history sibling in reverse")
    );
    assert!(
        kagemusha_branch_claims_conflict_v2(&change, &alternate_change)
            .expect("equal change paths")
    );

    let other_root = Claim::root([0x44; 32]).expect("other root");
    assert!(
        !kagemusha_branch_claims_conflict_v2(&recipient, &other_root)
            .expect("independent lineages")
    );

    let recipient_archive = norito::to_bytes(&recipient).expect("persist recipient claim");
    let change_archive = norito::to_bytes(&change).expect("persist change claim");
    let restored_recipient: Claim =
        norito::decode_from_bytes(&recipient_archive).expect("restore recipient claim");
    let restored_change: Claim =
        norito::decode_from_bytes(&change_archive).expect("restore change claim");
    assert_eq!(recipient, restored_recipient);
    assert!(
        !kagemusha_branch_claims_conflict_v2(&restored_recipient, &restored_change)
            .expect("restored consistent siblings")
    );

    let mut noncanonical_path = recipient.clone();
    noncanonical_path.path.path_bits[7] = 1;
    assert!(kagemusha_branch_claims_conflict_v2(&noncanonical_path, &change).is_err());
    assert!(kagemusha_branch_claims_conflict_v2(&change, &noncanonical_path).is_err());

    let mut zero_tag = recipient;
    zero_tag.transition_tags.fill(0);
    assert!(kagemusha_branch_claims_conflict_v2(&zero_tag, &change).is_err());
    assert!(kagemusha_branch_claims_conflict_v2(&change, &zero_tag).is_err());
}

#[test]
fn jvm_exact_state_projection_contract_is_versioned_and_bounded() {
    assert_eq!(java_kagemusha_projection_version_v1(), [0, 0, 0, 1]);
    assert_eq!(
        java_kagemusha_count_v1(1, "branchClaims").expect("one claim"),
        [0, 0, 0, 1]
    );
    assert_eq!(
        java_kagemusha_count_v1(2, "branchClaims").expect("two claims"),
        [0, 0, 0, 2]
    );
    assert!(java_kagemusha_count_v1(0, "branchClaims").is_err());
    assert!(java_kagemusha_count_v1(3, "branchClaims").is_err());
    assert_eq!(
        KAGEMUSHA_JVM_EXACT_STATE_PROJECTION_VERSION_V1, 1,
        "the stable V2 projection tuple remains version 1 under ABI 21"
    );

    let source = BRIDGE_SOURCE_FOR_TESTS;
    let init_projection = source
        .split_once("fn java_native_kagemusha_project_init_result_v4(")
        .expect("V4 init projection")
        .1
        .split_once("fn java_native_kagemusha_project_split_result_v4(")
        .expect("end of V4 init projection")
        .0;
    for required in [
        "result.membership_witness",
        "result.topup_provenance",
        "java_kagemusha_append_branch_projection_v1",
    ] {
        assert!(
            init_projection.contains(required),
            "init projection must retain {required}"
        );
    }
    assert!(
        !init_projection.contains("opening"),
        "init projection must never export a local note opening"
    );

    let redeem_projection = source
        .split_once("fn java_native_kagemusha_project_redeem_build_result_v4(")
        .expect("V4 redemption projection")
        .1
        .split_once("fn java_native_kagemusha_prepare_acknowledgement_v2(")
        .expect("end of V4 redemption projection")
        .0;
    assert!(
        redeem_projection.contains("offline_change_topup_provenance"),
        "redemption change projection must retain provenance"
    );
    assert!(
        !redeem_projection.contains("opening"),
        "redemption projection must never export a local change opening"
    );
}

#[cfg(all(
    feature = "kagemusha-candidate-evidence-lab",
    not(feature = "privacy-production-enabled")
))]
#[test]
fn candidate_lab_inventory_rejects_wrong_count_order_and_substitution() {
    let handles = (1_u64..=8)
        .map(|counter| KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_ARTIFACT_HANDLE_NAMESPACE_V4 | counter)
        .collect::<Vec<_>>();
    let expected = (1_u8..=8).map(|seed| [seed; 32]).collect::<Vec<_>>();
    assert!(
        validate_kagemusha_candidate_evidence_lab_ordered_inventory_v4(
            &handles, &expected, &expected,
        )
        .is_ok()
    );

    assert!(
        validate_kagemusha_candidate_evidence_lab_ordered_inventory_v4(
            &handles[..7],
            &expected[..7],
            &expected[..7],
        )
        .is_err(),
        "seven artifacts must fail closed"
    );
    let mut nine_handles = handles.clone();
    nine_handles.push(KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_ARTIFACT_HANDLE_NAMESPACE_V4 | 9);
    let mut nine_digests = expected.clone();
    nine_digests.push([9; 32]);
    assert!(
        validate_kagemusha_candidate_evidence_lab_ordered_inventory_v4(
            &nine_handles,
            &nine_digests,
            &nine_digests,
        )
        .is_err(),
        "nine artifacts must fail closed"
    );

    let mut reordered = expected.clone();
    reordered.swap(0, 1);
    assert!(
        validate_kagemusha_candidate_evidence_lab_ordered_inventory_v4(
            &handles, &reordered, &expected,
        )
        .is_err(),
        "reordered roles must fail closed"
    );
    let mut substituted = expected.clone();
    substituted[3] = [0xA5; 32];
    assert!(
        validate_kagemusha_candidate_evidence_lab_ordered_inventory_v4(
            &handles,
            &substituted,
            &expected,
        )
        .is_err(),
        "a substituted artifact must fail closed"
    );
}

#[cfg(all(
    feature = "kagemusha-candidate-evidence-lab",
    not(feature = "privacy-production-enabled")
))]
#[test]
fn candidate_lab_does_not_open_the_production_gate_or_handle_namespace() {
    assert!(
        !iroha_data_model::offline::KAGEMUSHA_RECURSIVE_SPEND_PROOF_BACKEND_AVAILABLE,
        "the evidence-lab feature must not enable production"
    );
    assert_eq!(
        require_kagemusha_recursive_spend_production_promotion_v4()
            .expect_err("production must remain unavailable")
            .code(),
        ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_UNAVAILABLE
    );
    require_kagemusha_candidate_evidence_lab_preproduction_v4()
        .expect("lab is explicitly pre-production");
    let lab_handle = KAGEMUSHA_CANDIDATE_EVIDENCE_LAB_ARTIFACT_HANDLE_NAMESPACE_V4 | 1;
    assert!(is_kagemusha_candidate_evidence_lab_artifact_handle_v4(
        lab_handle
    ));
    assert!(!is_kagemusha_recursive_spend_artifact_handle_v4(lab_handle));

    let mut output_handle = 99_u64;
    let status = unsafe {
        connect_norito_kagemusha_recursive_spend_artifact_begin_v4(
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            &mut output_handle,
        )
    };
    assert_eq!(status, ERR_KAGEMUSHA_RECURSIVE_SPEND_V4_UNAVAILABLE);
    assert_eq!(output_handle, 0);
}

#[cfg(all(
    feature = "kagemusha-candidate-evidence-lab",
    not(feature = "privacy-production-enabled")
))]
#[test]
fn candidate_lab_shared_lifecycle_never_reenters_the_production_registry() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let shared_lifecycle = source
        .split_once("fn execute_kagemusha_recursive_spend_init_v4(")
        .expect("shared V4 init executor")
        .1
        .split_once(
            "pub unsafe extern \"C\" fn connect_norito_kagemusha_recipient_output_derive_v2(",
        )
        .expect("end of shared V4 lifecycle executors")
        .0;
    assert!(
        !shared_lifecycle.contains("require_kagemusha_recursive_spend_artifact_binding_v4("),
        "a shared lifecycle executor must use its selected artifact-set view"
    );
    let redeem = shared_lifecycle
        .split_once("fn execute_kagemusha_recursive_spend_redeem_v4(")
        .expect("shared V4 redeem executor")
        .1
        .split_once("fn execute_kagemusha_recursive_spend_verify_v4(")
        .expect("end of shared V4 redeem executor")
        .0;
    assert!(
        redeem.contains("validate_kagemusha_topup_provenance_for_bundle_against_installed_v4(")
    );
}

#[cfg(all(
    feature = "kagemusha-candidate-evidence-lab",
    not(feature = "privacy-production-enabled")
))]
#[test]
fn candidate_lab_dynamic_request_surface_is_candidate_bound() {
    let source = BRIDGE_SOURCE_FOR_TESTS;
    let validator = source
        .split_once("fn java_native_kagemusha_candidate_lab_validate_branch_v4(")
        .expect("candidate-lab branch validator")
        .1
        .split_once("fn java_native_kagemusha_build_output_membership_paths_v4(")
        .expect("end of candidate-lab branch validator")
        .0;
    assert!(validator.contains("require_kagemusha_candidate_evidence_lab_artifact_binding_v4("));
    assert!(validator.contains("validate_kagemusha_recursive_spend_branch_against_installed_v4("));
    assert!(!validator.contains("require_kagemusha_recursive_spend_artifact_binding_v4("));

    let registry_selector = source
        .split_once("fn validate_java_kagemusha_topup_provenance_v4(")
        .expect("mode-safe Java provenance validator")
        .1
        .split_once("fn java_native_kagemusha_build_verify_request_v4(")
        .expect("end of mode-safe Java provenance validator")
        .0;
    assert!(registry_selector.contains("CandidateEvidenceLab"));
    assert!(
        registry_selector
            .contains("validate_kagemusha_topup_provenance_for_bundle_against_installed_v4(")
    );

    let duplicate_builder = source
        .split_once("fn java_native_kagemusha_build_append_request_with_policy_v4(")
        .expect("candidate-lab duplicate builder")
        .1
        .split_once("fn java_native_kagemusha_build_append_request_v4(")
        .expect("end of candidate-lab duplicate builder")
        .0;
    let validated = duplicate_builder
        .find("local.validate_shape()")
        .expect("single exact branch validation");
    let duplicated = duplicate_builder
        .find("local.previous_inputs.push(local.previous_inputs[0].clone())")
        .expect("post-validation exact branch duplication");
    assert!(validated < duplicated);
}

#[test]
fn candidate_lab_exports_are_off_by_default_and_feature_guarded() {
    let cargo = include_str!("../../../Cargo.toml");
    let feature_declaration =
        "kagemusha-candidate-evidence-lab = [\"iroha_core/kagemusha-candidate-evidence-lab\"]";
    assert!(cargo.contains(feature_declaration));
    let default_feature_prefix = cargo
        .split_once("[features]")
        .expect("bridge features")
        .1
        .split_once(feature_declaration)
        .expect("lab feature declaration")
        .0;
    assert!(
        !default_feature_prefix.contains("default ="),
        "the bridge has no default feature set that can select the lab"
    );

    let source = BRIDGE_SOURCE_FOR_TESTS;
    for export_prefix in [
        "pub unsafe extern \"C\" fn connect_norito_kagemusha_recursive_spend_candidate_lab_",
        "pub extern \"C\" fn connect_norito_kagemusha_recursive_spend_candidate_lab_",
        "pub unsafe extern \"system\" fn Java_org_hyperledger_iroha_sdk_kagemusha_candidate_lab_",
    ] {
        let mut offset = 0;
        while let Some(relative) = source[offset..].find(export_prefix) {
            let export = offset + relative;
            let guard_start = export.saturating_sub(500);
            assert!(
                source[guard_start..export]
                    .contains("feature = \"kagemusha-candidate-evidence-lab\""),
                "candidate-lab export is missing its compile-time feature guard"
            );
            offset = export + export_prefix.len();
        }
    }
    let header = BRIDGE_HEADER_FOR_TESTS;
    let declarations = header
        .split_once("#ifdef CONNECT_NORITO_KAGEMUSHA_CANDIDATE_EVIDENCE_LAB")
        .expect("lab header guard")
        .1
        .split_once("#endif")
        .expect("lab header guard end")
        .0;
    assert!(declarations.contains("candidate_lab_artifact_begin_v4"));
    assert!(declarations.contains("candidate_lab_redeem_v4"));
}

#[test]
fn java_fee_payment_intent_requires_typed_valid_json() {
    let intent = java_fee_payment_intent_from_json(
        br#"{"payer":"authority","value":{"charge_limits":[],"gas_limit":7}}"#,
    )
    .expect("valid authority fee payment");
    assert_eq!(intent.gas_limit().map(NonZeroU64::get), Some(7));
    assert!(intent.charge_limits().is_empty());

    let no_gas = java_fee_payment_intent_from_json(
        br#"{"payer":"authority","value":{"charge_limits":[],"gas_limit":null}}"#,
    )
    .expect("explicit null gas limit");
    assert_eq!(no_gas.gas_limit(), None);

    assert!(
        java_fee_payment_intent_from_json(
            br#"{"payer":"authority","value":{"charge_limits":[],"gas_asset_id":"xor#universal"}}"#,
        )
        .is_err()
    );
    assert!(
        java_fee_payment_intent_from_json(
            br#"{"payer":"authority","value":{"charge_limits":[],"gas_limit":0}}"#,
        )
        .is_err()
    );
}

#[test]
fn c_fee_payment_intent_is_required_and_rejects_legacy_fields() {
    let missing = unsafe { parse_fee_payment_intent_bridge(ptr::null(), 0) };
    assert!(matches!(missing, Err(BridgeError::FeePayment)));

    let legacy = br#"{"payer":"authority","value":{"charge_limits":[],"fee_sponsor":"alice"}}"#;
    let invalid =
        unsafe { parse_fee_payment_intent_bridge(legacy.as_ptr(), legacy.len() as c_ulong) };
    assert!(matches!(invalid, Err(BridgeError::FeePayment)));
}

#[test]
fn bridge_asset_transaction_checked_signing_verifies() {
    let keypair = fixture_key_pair(0x5A);
    let authority = AccountId::new(keypair.public_key().clone());
    let (signed_bytes, hash_bytes) = encode_asset_transaction_with_nonce_and_metadata(
        ChainId::from("bridge-checked-signing"),
        authority.clone(),
        1_736_000_000_000,
        None,
        None,
        FeePaymentIntent::authority(Vec::new(), None),
        Metadata::default(),
        keypair.private_key().clone(),
        || Executable::from(Vec::<InstructionBox>::new()),
    )
    .expect("checked bridge transaction signing should succeed");

    let signed =
        decode_signed_transaction(&signed_bytes).expect("decode versioned signed transaction");
    assert_eq!(hash_bytes, *signed.hash().as_ref());
    assert_eq!(signed.authority(), &authority);
    signed
        .verify_signature()
        .expect("checked bridge transaction signature should verify");
}
