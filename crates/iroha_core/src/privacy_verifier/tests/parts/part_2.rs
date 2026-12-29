#[test]
fn orchard_trusted_state_statement_and_authorization_tampering_fail_closed() {
    let fixture = orchard_fixture();

    let mut context = fixture.verification_context();
    context.orchard_state = None;
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, context),
        Err(PrivacyVerificationErrorV1::OrchardState(detail))
            if detail.code == PrivacyOrchardStateFailureCodeV1::MissingTrustedState
    ));

    let other_namespace = PrivacyNamespaceV1::new(
        PrivacyProtocolIdV1::OrchardHalo2ActionsV1,
        PrivacyNamespaceScopeV1::Pool(PrivacyPoolNamespaceV1 {
            pool_id: PrivacyPoolIdV1::new([0xC1; 32]),
        }),
    );
    let other_pool = PrivacyOrchardPoolSnapshotV1::canonical_bootstrap_for_test(
        other_namespace,
        PrivacyOrchardPoolBootstrapDigestV1::new([0xC2; 32]),
        fixture.snapshot.state().asset_definition_id().clone(),
        fixture.snapshot.state().reserve_account().clone(),
    );
    let mut context = fixture.verification_context();
    context.orchard_state = Some(&other_pool);
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, context),
        Err(PrivacyVerificationErrorV1::OrchardState(detail))
            if detail.code == PrivacyOrchardStateFailureCodeV1::NamespaceMismatch
    ));

    let wrong_asset = PrivacyOrchardPoolSnapshotV1::canonical_bootstrap_for_test(
        fixture.namespace,
        PrivacyOrchardPoolBootstrapDigestV1::new([0xC3; 32]),
        AssetDefinitionId::new(
            DomainId::try_new("privacy", "universal").expect("domain"),
            Name::from_str("wrong_orchard_asset").expect("name"),
        ),
        fixture.snapshot.state().reserve_account().clone(),
    );
    let mut context = fixture.verification_context();
    context.orchard_state = Some(&wrong_asset);
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, context),
        Err(PrivacyVerificationErrorV1::OrchardState(detail))
            if detail.code == PrivacyOrchardStateFailureCodeV1::AssetMismatch
    ));

    let mut stale_anchor = fixture.envelope.clone();
    let statement = orchard_statement_mut(&mut stale_anchor);
    statement.anchor = PrivacyRootV1::new([0xC4; 32]);
    statement.anchor_epoch += 1;
    refresh_statement_digest(&mut stale_anchor);
    assert!(matches!(
        verify_privacy_envelope_v1(&stale_anchor, fixture.verification_context()),
        Err(PrivacyVerificationErrorV1::OrchardState(detail))
            if detail.code == PrivacyOrchardStateFailureCodeV1::AnchorNotRetained
    ));

    let mut context = fixture.verification_context();
    context.current_height = 101;
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, context),
        Err(PrivacyVerificationErrorV1::OrchardState(detail))
            if detail.code == PrivacyOrchardStateFailureCodeV1::Expired
    ));

    let mut invalid_commitment = fixture.envelope.clone();
    orchard_statement_mut(&mut invalid_commitment).actions[0].note_commitment = [u8::MAX; 32];
    refresh_statement_digest(&mut invalid_commitment);
    assert!(matches!(
        verify_privacy_envelope_v1(
            &invalid_commitment,
            fixture.verification_context()
        ),
        Err(PrivacyVerificationErrorV1::OrchardState(detail))
            if detail.code == PrivacyOrchardStateFailureCodeV1::SuccessorDerivation
    ));

    let mut wrong_width = fixture.envelope.clone();
    orchard_statement_mut(&mut wrong_width).actions[0]
        .encrypted_note
        .pop();
    refresh_statement_digest(&mut wrong_width);
    assert!(matches!(
        verify_privacy_envelope_v1(&wrong_width, fixture.verification_context()),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));

    let public_mutations: [fn(&mut OrchardHalo2ActionsStatementV1); 7] = [
        |statement| statement.context.transaction_intent_digest.0[0] ^= 1,
        |statement| statement.actions[0].nullifier[0] ^= 1,
        |statement| statement.actions[0].randomized_key[0] ^= 1,
        |statement| statement.actions[0].ephemeral_key[0] ^= 1,
        |statement| statement.actions[0].encrypted_note[0] ^= 1,
        |statement| statement.actions[0].outgoing_ciphertext[0] ^= 1,
        |statement| statement.actions[0].value_commitment[0] ^= 1,
    ];
    for mutate in public_mutations {
        let mut changed = fixture.envelope.clone();
        mutate(orchard_statement_mut(&mut changed));
        refresh_statement_digest(&mut changed);
        assert!(
            matches!(
                verify_privacy_envelope_v1(&changed, fixture.verification_context()),
                Err(PrivacyVerificationErrorV1::NativeOrchard(_))
            ),
            "every native public field must be proof/signature bound"
        );
    }

    let mut changed_balance = fixture.envelope.clone();
    orchard_statement_mut(&mut changed_balance).value_balance = PrivacyValueBalanceV1 {
        direction: PrivacyValueBalanceDirectionV1::OutOfPool,
        amount: 1,
    };
    refresh_statement_digest(&mut changed_balance);
    assert!(matches!(
        verify_privacy_envelope_v1(&changed_balance, fixture.verification_context()),
        Err(PrivacyVerificationErrorV1::NativeOrchard(_))
    ));

    let PrivacyProofV1::OrchardHalo2ActionsV1(valid_proof) = &fixture.envelope.proof else {
        unreachable!("Orchard proof")
    };
    for invalid_bytes in [
        valid_proof.as_bytes()[..valid_proof.as_bytes().len() - 1].to_vec(),
        {
            let mut trailing = valid_proof.as_bytes().to_vec();
            trailing.push(0);
            trailing
        },
        {
            let mut corrupt = valid_proof.as_bytes().to_vec();
            corrupt[0] ^= 1;
            corrupt
        },
        {
            let mut corrupt = valid_proof.as_bytes().to_vec();
            let middle = corrupt.len() / 2;
            corrupt[middle] ^= 1;
            corrupt
        },
        {
            let mut corrupt = valid_proof.as_bytes().to_vec();
            let last = corrupt.len() - 1;
            corrupt[last] ^= 1;
            corrupt
        },
    ] {
        let mut changed = fixture.envelope.clone();
        changed.proof =
            PrivacyProofV1::OrchardHalo2ActionsV1(PrivacyProofBytesV1::new(invalid_bytes));
        assert!(matches!(
            verify_privacy_envelope_v1(&changed, fixture.verification_context()),
            Err(PrivacyVerificationErrorV1::NativeOrchard(_))
        ));
    }
}

#[test]
fn verified_fcmp_effect_uses_retained_anchor_and_current_mutation_head() {
    let fixture = fcmp_fixture();
    let effects = verify_privacy_envelope_v1(
        &fixture.envelope,
        fixture.verification_context(Some(&fixture.snapshot)),
    )
    .expect("valid FCMP++ transaction");
    let statement = match &fixture.envelope.statement {
        PrivacyStatementV1::MoneroFcmpPlusPlusV1(statement) => statement,
        _ => unreachable!("FCMP++ fixture"),
    };
    let effect = match effects.ledger() {
        VerifiedPrivacyLedgerEffectsV1::ProofManagedPool(effect) => effect,
        _ => panic!("missing FCMP++ ledger effect"),
    };
    assert_eq!(effect.namespace(), fixture.snapshot.namespace());
    assert_eq!(
        effect.bootstrap_digest(),
        fixture.snapshot.bootstrap_digest()
    );
    assert_eq!(effect.asset_definition_id(), &statement.asset_definition_id);
    assert_eq!(effect.current_root(), fixture.snapshot.current_root());
    assert_eq!(effect.current_epoch(), fixture.snapshot.current_epoch());
    assert_eq!(effect.next_epoch(), fixture.snapshot.current_epoch() + 1);
    assert_eq!(effect.value_balance(), None);
    let expected_successor = fixture
        .snapshot
        .derive_fcmp_successor(&statement.outputs)
        .expect("authoritative FCMP++ successor");
    assert_eq!(
        effect.next_root(),
        expected_successor.root().history_commitment()
    );
    match effect.transition() {
        VerifiedProofManagedPoolTransitionV1::Fcmp {
            key_images,
            outputs,
            successor_state,
        } => {
            assert_eq!(
                key_images,
                &statement
                    .inputs
                    .iter()
                    .map(|input| input.key_image)
                    .collect::<Vec<_>>()
            );
            assert_eq!(outputs, &statement.outputs);
            assert_eq!(successor_state, &expected_successor);
        }
        VerifiedProofManagedPoolTransitionV1::IvmPrivateNote { .. }
        | VerifiedProofManagedPoolTransitionV1::PqMasp { .. } => {
            panic!("FCMP++ effect carried a private-note frontier")
        }
    }

    // Membership remains valid under the retained origin root even after
    // an unrelated output advances the authoritative mutation head.
    let (unrelated_native, _, _) = fcmp_test_spendable_output_v1(83, 89, 97, 1, 101);
    let unrelated = model_fcmp_output(unrelated_native);
    let advanced = fixture.snapshot.with_fcmp_successor_for_test(&[unrelated]);
    let historical = verify_privacy_envelope_v1(
        &fixture.envelope,
        fixture.verification_context(Some(&advanced)),
    )
    .expect("retained historical FCMP++ anchor");
    let historical_effect = match historical.ledger() {
        VerifiedPrivacyLedgerEffectsV1::ProofManagedPool(effect) => effect,
        _ => panic!("missing historical-anchor FCMP++ effect"),
    };
    assert_eq!(historical_effect.current_root(), advanced.current_root());
    assert_eq!(historical_effect.current_epoch(), advanced.current_epoch());
    assert_ne!(
        historical_effect.current_root(),
        statement.output_set_root.history_commitment()
    );
    let historical_successor = advanced
        .derive_fcmp_successor(&statement.outputs)
        .expect("current-head FCMP++ successor");
    assert_eq!(
        historical_effect.next_root(),
        historical_successor.root().history_commitment()
    );
}

#[test]
fn private_ivm_preflight_uses_retained_anchor_and_current_mutation_head() {
    let fixture = IvmPrivateNotePreflightFixture::new();
    let prepared = prepare_ivm_private_note_transition_v1(
        &fixture.statement,
        fixture.expected_namespace(),
        Some(&fixture.snapshot),
    )
    .expect("canonical private-IVM preflight");
    let expected = fixture
        .snapshot
        .derive_note_successor(&fixture.statement.output_commitments)
        .expect("origin-head private-IVM successor");
    assert_eq!(prepared.namespace, fixture.snapshot.namespace());
    assert_eq!(
        prepared.bootstrap_digest,
        fixture.snapshot.bootstrap_digest()
    );
    assert_eq!(prepared.current_root, fixture.snapshot.current_root());
    assert_eq!(prepared.current_epoch, fixture.snapshot.current_epoch());
    assert_eq!(prepared.successor_state, expected);

    let unrelated = PrivacyCommitmentV1::new([0xD2; 32]);
    let advanced = fixture
        .snapshot
        .with_private_note_successor_for_test(&[unrelated]);
    let historical = prepare_ivm_private_note_transition_v1(
        &fixture.statement,
        fixture.expected_namespace(),
        Some(&advanced),
    )
    .expect("retained historical private-IVM anchor");
    assert_eq!(historical.current_root, advanced.current_root());
    assert_eq!(historical.current_epoch, advanced.current_epoch());
    assert_ne!(historical.current_root, fixture.statement.state_root);
    assert_ne!(historical.current_epoch, fixture.statement.root_epoch);
    let expected_from_current = advanced
        .derive_note_successor(&fixture.statement.output_commitments)
        .expect("current-head private-IVM successor");
    assert_eq!(historical.successor_state, expected_from_current);
    assert_eq!(
        historical.successor_state.epoch(),
        advanced.current_epoch() + 1
    );
}

#[test]
fn private_ivm_preflight_rejects_state_namespace_anchor_and_ciphertext_adversaries() {
    let fixture = IvmPrivateNotePreflightFixture::new();
    let pristine = fixture.snapshot.clone();
    let namespace = fixture.expected_namespace();

    assert!(matches!(
        prepare_ivm_private_note_transition_v1(&fixture.statement, namespace, None),
        Err(PrivacyVerificationErrorV1::IvmPrivateNoteState(detail))
            if detail.code
                == PrivacyIvmPrivateNoteStateFailureCodeV1::MissingTrustedState
    ));

    let no_current = fixture.snapshot.without_retained_current_root_for_test();
    assert!(matches!(
        prepare_ivm_private_note_transition_v1(
            &fixture.statement,
            namespace,
            Some(&no_current),
        ),
        Err(PrivacyVerificationErrorV1::IvmPrivateNoteState(detail))
            if detail.code
                == PrivacyIvmPrivateNoteStateFailureCodeV1::CurrentRootNotRetained
    ));
    let inconsistent = fixture
        .snapshot
        .with_inconsistent_note_output_count_for_test();
    assert!(matches!(
        prepare_ivm_private_note_transition_v1(
            &fixture.statement,
            namespace,
            Some(&inconsistent),
        ),
        Err(PrivacyVerificationErrorV1::IvmPrivateNoteState(detail))
            if detail.code == PrivacyIvmPrivateNoteStateFailureCodeV1::FrontierMismatch
    ));

    let advanced = fixture
        .snapshot
        .with_private_note_successor_for_test(&[PrivacyCommitmentV1::new([0xD3; 32])]);
    let evicted = advanced
        .without_retained_root_for_test(fixture.statement.root_epoch, fixture.statement.state_root);
    assert!(matches!(
        prepare_ivm_private_note_transition_v1(
            &fixture.statement,
            namespace,
            Some(&evicted),
        ),
        Err(PrivacyVerificationErrorV1::IvmPrivateNoteState(detail))
            if detail.code == PrivacyIvmPrivateNoteStateFailureCodeV1::AnchorNotRetained
    ));

    let mut unknown_anchor = fixture.statement.clone();
    let mut unknown_root = unknown_anchor.state_root.into_bytes();
    unknown_root[0] ^= 1;
    unknown_anchor.state_root = PrivacyRootV1::new(unknown_root);
    assert!(matches!(
        prepare_ivm_private_note_transition_v1(
            &unknown_anchor,
            namespace,
            Some(&fixture.snapshot),
        ),
        Err(PrivacyVerificationErrorV1::IvmPrivateNoteState(detail))
            if detail.code == PrivacyIvmPrivateNoteStateFailureCodeV1::AnchorNotRetained
    ));

    for (pool_id, program_id) in [
        (
            PrivacyPoolIdV1::new([0xD4; 32]),
            fixture.statement.program_id,
        ),
        (
            fixture.statement.pool_id,
            iroha_data_model::privacy::PrivacyProgramIdV1::new([0xD5; 32]),
        ),
    ] {
        let other = PrivacyProofManagedPoolSnapshotV1::canonical_private_note_bootstrap_for_test(
            PrivacyProofManagedPoolBootstrapV1::IrohaIvmPrivateNoteStarkV1(
                PrivacyIvmPrivateNotePoolBootstrapV1 {
                    pool_id,
                    asset_definition_id: fixture.statement.asset_definition_id.clone(),
                    reserve_account: fixture.reserve_account.clone(),
                    program_id,
                    initial_note_commitments: vec![fixture.input_commitment],
                },
            ),
        );
        assert!(matches!(
            prepare_ivm_private_note_transition_v1(
                &fixture.statement,
                namespace,
                Some(&other),
            ),
            Err(PrivacyVerificationErrorV1::IvmPrivateNoteState(detail))
                if detail.code == PrivacyIvmPrivateNoteStateFailureCodeV1::NamespaceMismatch
        ));
    }

    let wrong_asset = PrivacyProofManagedPoolSnapshotV1::canonical_private_note_bootstrap_for_test(
        PrivacyProofManagedPoolBootstrapV1::IrohaIvmPrivateNoteStarkV1(
            PrivacyIvmPrivateNotePoolBootstrapV1 {
                pool_id: fixture.statement.pool_id,
                asset_definition_id: AssetDefinitionId::new(
                    DomainId::try_new("privacy", "universal").expect("domain"),
                    Name::from_str("wrong_private_asset").expect("name"),
                ),
                reserve_account: fixture.reserve_account.clone(),
                program_id: fixture.statement.program_id,
                initial_note_commitments: vec![fixture.input_commitment],
            },
        ),
    );
    assert!(matches!(
        prepare_ivm_private_note_transition_v1(
            &fixture.statement,
            namespace,
            Some(&wrong_asset),
        ),
        Err(PrivacyVerificationErrorV1::IvmPrivateNoteState(detail))
            if detail.code == PrivacyIvmPrivateNoteStateFailureCodeV1::AssetMismatch
    ));

    let mut invalid_key = fixture.statement.clone();
    invalid_key.encrypted_outputs[0].ephemeral_public_key =
        PrivacyEncryptionKeyV1::new([u8::MAX; 32]);
    assert!(matches!(
        prepare_ivm_private_note_transition_v1(&invalid_key, namespace, Some(&fixture.snapshot),),
        Err(PrivacyVerificationErrorV1::NativeIvmPrivateNote(_))
    ));
    let mut mismatched_commitment = fixture.statement.clone();
    mismatched_commitment.output_commitments[0] = PrivacyCommitmentV1::new([0xD6; 32]);
    assert!(matches!(
        prepare_ivm_private_note_transition_v1(
            &mismatched_commitment,
            namespace,
            Some(&fixture.snapshot),
        ),
        Err(PrivacyVerificationErrorV1::NativeIvmPrivateNote(_))
    ));
    let mut omitted_ciphertext = fixture.statement.clone();
    omitted_ciphertext.encrypted_outputs.clear();
    assert!(matches!(
        prepare_ivm_private_note_transition_v1(
            &omitted_ciphertext,
            namespace,
            Some(&fixture.snapshot),
        ),
        Err(PrivacyVerificationErrorV1::NativeIvmPrivateNote(_))
    ));

    assert_eq!(fixture.snapshot, pristine);
}

#[test]
fn pq_masp_preflight_uses_retained_anchor_and_current_mutation_head() {
    let fixture = PqMaspPreflightFixture::new();
    let prepared = prepare_pq_masp_transition_v1(
        &fixture.statement,
        fixture.expected_namespace(),
        Some(&fixture.snapshot),
    )
    .expect("canonical PQ-MASP preflight");
    let expected = fixture
        .snapshot
        .derive_note_successor(&fixture.statement.output_commitments)
        .expect("origin-head PQ-MASP successor");
    assert_eq!(prepared.namespace, fixture.snapshot.namespace());
    assert_eq!(
        prepared.bootstrap_digest,
        fixture.snapshot.bootstrap_digest()
    );
    assert_eq!(prepared.current_root, fixture.snapshot.current_root());
    assert_eq!(prepared.current_epoch, fixture.snapshot.current_epoch());
    assert_eq!(prepared.successor_state, expected);

    let unrelated = PrivacyCommitmentV1::new([0xE2; 32]);
    let advanced = fixture
        .snapshot
        .with_pq_masp_successor_for_test(&[unrelated]);
    let historical = prepare_pq_masp_transition_v1(
        &fixture.statement,
        fixture.expected_namespace(),
        Some(&advanced),
    )
    .expect("retained historical PQ-MASP anchor");
    assert_eq!(historical.current_root, advanced.current_root());
    assert_eq!(historical.current_epoch, advanced.current_epoch());
    assert_ne!(historical.current_root, fixture.statement.anchor);
    assert_ne!(historical.current_epoch, fixture.statement.anchor_epoch);
    let expected_from_current = advanced
        .derive_note_successor(&fixture.statement.output_commitments)
        .expect("current-head PQ-MASP successor");
    assert_eq!(historical.successor_state, expected_from_current);
    assert_eq!(
        historical.successor_state.epoch(),
        advanced.current_epoch() + 1
    );
}

#[test]
fn pq_masp_preflight_rejects_trusted_state_and_ciphertext_adversaries() {
    let fixture = PqMaspPreflightFixture::new();
    let pristine = fixture.snapshot.clone();
    let namespace = fixture.expected_namespace();

    assert!(matches!(
        prepare_pq_masp_transition_v1(&fixture.statement, namespace, None),
        Err(PrivacyVerificationErrorV1::PqMaspState(detail))
            if detail.code == PrivacyPqMaspStateFailureCodeV1::MissingTrustedState
    ));

    let no_current = fixture.snapshot.without_retained_current_root_for_test();
    assert!(matches!(
        prepare_pq_masp_transition_v1(&fixture.statement, namespace, Some(&no_current)),
        Err(PrivacyVerificationErrorV1::PqMaspState(detail))
            if detail.code == PrivacyPqMaspStateFailureCodeV1::CurrentRootNotRetained
    ));
    let inconsistent = fixture
        .snapshot
        .with_inconsistent_note_output_count_for_test();
    assert!(matches!(
        prepare_pq_masp_transition_v1(&fixture.statement, namespace, Some(&inconsistent)),
        Err(PrivacyVerificationErrorV1::PqMaspState(detail))
            if detail.code == PrivacyPqMaspStateFailureCodeV1::FrontierMismatch
    ));

    let advanced = fixture
        .snapshot
        .with_pq_masp_successor_for_test(&[PrivacyCommitmentV1::new([0xE3; 32])]);
    let evicted = advanced
        .without_retained_root_for_test(fixture.statement.anchor_epoch, fixture.statement.anchor);
    assert!(matches!(
        prepare_pq_masp_transition_v1(&fixture.statement, namespace, Some(&evicted)),
        Err(PrivacyVerificationErrorV1::PqMaspState(detail))
            if detail.code == PrivacyPqMaspStateFailureCodeV1::AnchorNotRetained
    ));

    let mut unknown_anchor = fixture.statement.clone();
    let mut unknown_root = unknown_anchor.anchor.into_bytes();
    unknown_root[0] ^= 1;
    unknown_anchor.anchor = PrivacyRootV1::new(unknown_root);
    assert!(matches!(
        prepare_pq_masp_transition_v1(
            &unknown_anchor,
            namespace,
            Some(&fixture.snapshot),
        ),
        Err(PrivacyVerificationErrorV1::PqMaspState(detail))
            if detail.code == PrivacyPqMaspStateFailureCodeV1::AnchorNotRetained
    ));

    let other_pool = PrivacyProofManagedPoolSnapshotV1::canonical_pq_masp_bootstrap_for_test(
        PrivacyProofManagedPoolBootstrapV1::PqMaspStarkV0(PrivacyPqMaspPoolBootstrapV1 {
            pool_id: PrivacyPoolIdV1::new([0xE4; 32]),
            asset_definition_id: fixture.statement.asset_definition_id.clone(),
            initial_note_commitments: vec![fixture.input_commitment],
        }),
    );
    assert!(matches!(
        prepare_pq_masp_transition_v1(&fixture.statement, namespace, Some(&other_pool)),
        Err(PrivacyVerificationErrorV1::PqMaspState(detail))
            if detail.code == PrivacyPqMaspStateFailureCodeV1::NamespaceMismatch
    ));

    let ivm = IvmPrivateNotePreflightFixture::new();
    let cross_protocol = ivm.snapshot.with_namespace_for_test(namespace);
    assert!(matches!(
        prepare_pq_masp_transition_v1(
            &fixture.statement,
            namespace,
            Some(&cross_protocol),
        ),
        Err(PrivacyVerificationErrorV1::PqMaspState(detail))
            if detail.code == PrivacyPqMaspStateFailureCodeV1::ProtocolOrRoleMismatch
    ));
    let wrong_role = fixture
        .snapshot
        .with_root_role_for_test(PrivacyRootRoleV1::ProgramState);
    assert!(matches!(
        prepare_pq_masp_transition_v1(&fixture.statement, namespace, Some(&wrong_role)),
        Err(PrivacyVerificationErrorV1::PqMaspState(detail))
            if detail.code == PrivacyPqMaspStateFailureCodeV1::ProtocolOrRoleMismatch
    ));

    let wrong_asset = PrivacyProofManagedPoolSnapshotV1::canonical_pq_masp_bootstrap_for_test(
        PrivacyProofManagedPoolBootstrapV1::PqMaspStarkV0(PrivacyPqMaspPoolBootstrapV1 {
            pool_id: fixture.statement.pool_id,
            asset_definition_id: AssetDefinitionId::new(
                DomainId::try_new("privacy", "universal").expect("domain"),
                Name::from_str("wrong_pq_asset").expect("name"),
            ),
            initial_note_commitments: vec![fixture.input_commitment],
        }),
    );
    assert!(matches!(
        prepare_pq_masp_transition_v1(&fixture.statement, namespace, Some(&wrong_asset)),
        Err(PrivacyVerificationErrorV1::PqMaspState(detail))
            if detail.code == PrivacyPqMaspStateFailureCodeV1::AssetMismatch
    ));

    let mut mismatched_commitment = fixture.statement.clone();
    mismatched_commitment.encrypted_outputs[0].commitment = PrivacyCommitmentV1::new([0xE5; 32]);
    assert!(matches!(
        prepare_pq_masp_transition_v1(&mismatched_commitment, namespace, Some(&fixture.snapshot),),
        Err(PrivacyVerificationErrorV1::NativePqMasp(_))
    ));
    let mut corrupt_ciphertext = fixture.statement.clone();
    corrupt_ciphertext.encrypted_outputs[0].ciphertext[0] ^= 1;
    assert!(matches!(
        prepare_pq_masp_transition_v1(&corrupt_ciphertext, namespace, Some(&fixture.snapshot),),
        Err(PrivacyVerificationErrorV1::NativePqMasp(_))
    ));
    let mut wrong_key_digest = fixture.statement.clone();
    wrong_key_digest.note_encryption_key_digest = PrivacyNoteEncryptionKeyDigestV1::new([0xE6; 32]);
    assert!(matches!(
        prepare_pq_masp_transition_v1(&wrong_key_digest, namespace, Some(&fixture.snapshot),),
        Err(PrivacyVerificationErrorV1::NativePqMasp(_))
    ));

    let mut reordered_keys = fixture.statement.clone();
    let mut second_commitment = reordered_keys.output_commitments[0].into_bytes();
    second_commitment[0] ^= 1;
    let second_commitment = PrivacyCommitmentV1::new(second_commitment);
    let mut second_output = reordered_keys.encrypted_outputs[0].clone();
    second_output.commitment = second_commitment;
    second_output.recipient = PrivacyRecipientIdV1::new([0xE7; 32]);
    reordered_keys.output_commitments.push(second_commitment);
    reordered_keys.encrypted_outputs.push(second_output);
    reordered_keys.note_encryption_key_digest =
        derive_pq_masp_note_encryption_keys_digest_v1(&reordered_keys)
            .expect("canonical ordered two-output encryption digest");
    let [first, second] = reordered_keys.encrypted_outputs.as_mut_slice() else {
        panic!("adversarial statement must have exactly two encrypted outputs");
    };
    core::mem::swap(&mut first.recipient, &mut second.recipient);
    let ordered_namespace = PrivacyNamespaceV1::from_statement(&PrivacyStatementV1::PqMaspStarkV0(
        reordered_keys.clone(),
    ));
    assert!(matches!(
        prepare_pq_masp_transition_v1(
            &reordered_keys,
            ordered_namespace,
            Some(&fixture.snapshot),
        ),
        Err(PrivacyVerificationErrorV1::NativePqMasp(detail))
            if matches!(
                detail.source,
                PrivacyPqMaspNativeFailureSourceV1::Ciphertext(
                    PqMaspWireErrorV1::EncryptedOutputBinding
                )
            )
    ));

    let mut omitted_ciphertext = fixture.statement.clone();
    omitted_ciphertext.encrypted_outputs.clear();
    assert!(matches!(
        prepare_pq_masp_transition_v1(&omitted_ciphertext, namespace, Some(&fixture.snapshot),),
        Err(PrivacyVerificationErrorV1::NativePqMasp(_))
    ));

    assert_eq!(fixture.snapshot, pristine);
}

#[test]
fn pq_masp_outer_authorization_and_inner_stark_are_independently_fail_closed() {
    let fixture = PqMaspPreflightFixture::new();
    let pristine = fixture.snapshot.clone();
    let authorization_keys = generate_mldsa_keypair_from_seed(
        MlDsaSuite::MlDsa65,
        HedgedRngSeed::from_entropy([0xE7; 32]),
        b"pq-masp-runtime-authorization",
    )
    .expect("ML-DSA authorization key");
    let key_digest = derive_pq_masp_authorization_key_digest_v1(authorization_keys.public_key())
        .expect("authorization key digest");
    let mut statement = fixture.statement.clone();
    statement.authorization_key_digest = key_digest;
    let unsigned = fixture.envelope(statement.clone(), Vec::new());
    let invalid_inner = vec![0xA5; 64];
    let consensus_binding = PrivacyNativeConsensusBindingV1::new(
        &statement.context,
        [0xA7; 32],
        &TEST_CONSENSUS_LIMITS,
    )
    .expect("canonical runtime PQ-MASP consensus binding");
    let consensus_binding_digest = consensus_binding
        .digest()
        .expect("canonical runtime PQ-MASP binding digest");
    let outer = authorize_pq_masp_stark_proof_v1(
        unsigned.statement_digest,
        consensus_binding_digest,
        key_digest,
        authorization_keys.secret_key(),
        &invalid_inner,
        HedgedRngSeed::from_entropy([0xE8; 32]),
    )
    .expect("canonical PQA1 wrapper");
    let envelope = fixture.envelope(statement.clone(), outer.clone());
    let (_, activation) = active_profile();
    let chain_id = statement.context.chain_id.clone();
    let context = || {
        let mut context = verification_context(&activation, &chain_id);
        context.proof_managed_state = Some(&fixture.snapshot);
        context
    };

    // A valid PQA1 wrapper around non-PQS1 bytes reaches and is rejected
    // by the inner native STARK verifier.
    assert!(matches!(
        verify_pq_masp_action_v1(
            &statement,
            envelope.proof.bytes(),
            &envelope,
            &context(),
        ),
        Err(PrivacyVerificationErrorV1::NativePqMasp(detail))
            if matches!(
                detail.source,
                PrivacyPqMaspNativeFailureSourceV1::Proof(_)
            )
    ));

    let mut changed_genesis_context = context();
    let proving_genesis = changed_genesis_context.genesis_hash;
    changed_genesis_context.genesis_hash[0] ^= 1;
    assert_ne!(proving_genesis, [0; 32]);
    assert_ne!(changed_genesis_context.genesis_hash, [0; 32]);
    assert_ne!(changed_genesis_context.genesis_hash, proving_genesis);
    let changed_genesis_error = verify_pq_masp_action_v1(
        &statement,
        envelope.proof.bytes(),
        &envelope,
        &changed_genesis_context,
    )
    .expect_err("the exact PQ-MASP outer authorization must not replay across genesis");
    assert!(
        matches!(
            changed_genesis_error,
            PrivacyVerificationErrorV1::NativePqMasp(ref detail)
            if matches!(
                detail.source,
                PrivacyPqMaspNativeFailureSourceV1::Authorization(
                    PqMaspWireErrorV1::AuthorizationFailed
                )
            )
        ),
        "changed genesis must fail the PQ-MASP native authorization layer: \
             {changed_genesis_error:?}"
    );

    let mut changed_inner = outer.clone();
    *changed_inner.last_mut().expect("inner proof byte") ^= 1;
    let changed_inner_envelope = fixture.envelope(statement.clone(), changed_inner);
    assert!(matches!(
        verify_pq_masp_action_v1(
            &statement,
            changed_inner_envelope.proof.bytes(),
            &changed_inner_envelope,
            &context(),
        ),
        Err(PrivacyVerificationErrorV1::NativePqMasp(detail))
            if matches!(
                detail.source,
                PrivacyPqMaspNativeFailureSourceV1::Authorization(_)
            )
    ));

    let mut changed_signature = outer.clone();
    changed_signature[2_000] ^= 1;
    let changed_signature_envelope = fixture.envelope(statement.clone(), changed_signature);
    assert!(matches!(
        verify_pq_masp_action_v1(
            &statement,
            changed_signature_envelope.proof.bytes(),
            &changed_signature_envelope,
            &context(),
        ),
        Err(PrivacyVerificationErrorV1::NativePqMasp(detail))
            if matches!(
                detail.source,
                PrivacyPqMaspNativeFailureSourceV1::Authorization(_)
            )
    ));

    let wrong_keys = generate_mldsa_keypair_from_seed(
        MlDsaSuite::MlDsa65,
        HedgedRngSeed::from_entropy([0xE9; 32]),
        b"pq-masp-runtime-wrong-authorization",
    )
    .expect("wrong ML-DSA authorization key");
    let wrong_key_digest = derive_pq_masp_authorization_key_digest_v1(wrong_keys.public_key())
        .expect("wrong key digest");
    let wrong_key_outer = authorize_pq_masp_stark_proof_v1(
        envelope.statement_digest,
        consensus_binding_digest,
        wrong_key_digest,
        wrong_keys.secret_key(),
        &invalid_inner,
        HedgedRngSeed::from_entropy([0xEA; 32]),
    )
    .expect("wrong-key PQA1 wrapper");
    let wrong_key_envelope = fixture.envelope(statement.clone(), wrong_key_outer);
    assert!(matches!(
        verify_pq_masp_action_v1(
            &statement,
            wrong_key_envelope.proof.bytes(),
            &wrong_key_envelope,
            &context(),
        ),
        Err(PrivacyVerificationErrorV1::NativePqMasp(detail))
            if matches!(
                detail.source,
                PrivacyPqMaspNativeFailureSourceV1::Authorization(
                    PqMaspWireErrorV1::AuthorizationKeyMismatch
                )
            )
    ));

    let mut wrong_authorization_epoch = statement.clone();
    wrong_authorization_epoch.authorization_epoch += 1;
    let wrong_authorization_epoch_envelope =
        fixture.envelope(wrong_authorization_epoch.clone(), outer.clone());
    assert!(matches!(
        verify_pq_masp_action_v1(
            &wrong_authorization_epoch,
            wrong_authorization_epoch_envelope.proof.bytes(),
            &wrong_authorization_epoch_envelope,
            &context(),
        ),
        Err(PrivacyVerificationErrorV1::NativePqMasp(detail))
            if matches!(
                detail.source,
                PrivacyPqMaspNativeFailureSourceV1::Authorization(
                    PqMaspWireErrorV1::AuthorizationFailed
                )
            )
    ));

    let mut wrong_epoch = statement.clone();
    wrong_epoch.anchor_epoch += 1;
    wrong_epoch.authorization_epoch += 1;
    let wrong_epoch_envelope = fixture.envelope(wrong_epoch.clone(), outer.clone());
    assert!(matches!(
        verify_pq_masp_action_v1(
            &wrong_epoch,
            wrong_epoch_envelope.proof.bytes(),
            &wrong_epoch_envelope,
            &context(),
        ),
        Err(PrivacyVerificationErrorV1::PqMaspState(detail))
            if detail.code == PrivacyPqMaspStateFailureCodeV1::AnchorNotRetained
    ));

    let mut wrong_anchor = statement.clone();
    let mut root = wrong_anchor.anchor.into_bytes();
    root[0] ^= 1;
    wrong_anchor.anchor = PrivacyRootV1::new(root);
    let wrong_anchor_envelope = fixture.envelope(wrong_anchor.clone(), outer);
    assert!(matches!(
        verify_pq_masp_action_v1(
            &wrong_anchor,
            wrong_anchor_envelope.proof.bytes(),
            &wrong_anchor_envelope,
            &context(),
        ),
        Err(PrivacyVerificationErrorV1::PqMaspState(detail))
            if detail.code == PrivacyPqMaspStateFailureCodeV1::AnchorNotRetained
    ));

    assert_eq!(fixture.snapshot, pristine);
}

#[test]
fn fcmp_trusted_state_and_anchor_fail_closed_without_mutation() {
    let fixture = fcmp_fixture();
    let pristine = fixture.snapshot.clone();

    assert!(matches!(
        verify_privacy_envelope_v1(
            &fixture.envelope,
            fixture.verification_context(None)
        ),
        Err(PrivacyVerificationErrorV1::FcmpState(detail))
            if detail.code == PrivacyFcmpStateFailureCodeV1::MissingTrustedState
    ));

    let statement = match &fixture.envelope.statement {
        PrivacyStatementV1::MoneroFcmpPlusPlusV1(statement) => statement,
        _ => unreachable!("FCMP++ fixture"),
    };
    let other_namespace = PrivacyProofManagedPoolSnapshotV1::canonical_fcmp_bootstrap_for_test(
        PrivacyProofManagedPoolBootstrapV1::MoneroFcmpPlusPlusV1(PrivacyFcmpPoolBootstrapV1 {
            pool_id: PrivacyPoolIdV1::new([0xC5; 32]),
            asset_definition_id: statement.asset_definition_id.clone(),
            initial_outputs: vec![fixture.initial_output],
        }),
    );
    assert!(matches!(
        verify_privacy_envelope_v1(
            &fixture.envelope,
            fixture.verification_context(Some(&other_namespace))
        ),
        Err(PrivacyVerificationErrorV1::FcmpState(detail))
            if detail.code == PrivacyFcmpStateFailureCodeV1::NamespaceMismatch
    ));

    let wrong_asset = PrivacyProofManagedPoolSnapshotV1::canonical_fcmp_bootstrap_for_test(
        PrivacyProofManagedPoolBootstrapV1::MoneroFcmpPlusPlusV1(PrivacyFcmpPoolBootstrapV1 {
            pool_id: statement.pool_id,
            asset_definition_id: AssetDefinitionId::new(
                DomainId::try_new("privacy", "universal").expect("domain"),
                Name::from_str("wrong_fcmp_asset").expect("name"),
            ),
            initial_outputs: vec![fixture.initial_output],
        }),
    );
    assert!(matches!(
        verify_privacy_envelope_v1(
            &fixture.envelope,
            fixture.verification_context(Some(&wrong_asset))
        ),
        Err(PrivacyVerificationErrorV1::FcmpState(detail))
            if detail.code == PrivacyFcmpStateFailureCodeV1::AssetMismatch
    ));

    let no_current = fixture.snapshot.without_retained_current_root_for_test();
    assert!(matches!(
        verify_privacy_envelope_v1(
            &fixture.envelope,
            fixture.verification_context(Some(&no_current))
        ),
        Err(PrivacyVerificationErrorV1::FcmpState(detail))
            if detail.code == PrivacyFcmpStateFailureCodeV1::CurrentRootNotRetained
    ));
    let inconsistent = fixture
        .snapshot
        .with_inconsistent_fcmp_output_count_for_test();
    assert!(matches!(
        verify_privacy_envelope_v1(
            &fixture.envelope,
            fixture.verification_context(Some(&inconsistent))
        ),
        Err(PrivacyVerificationErrorV1::FcmpState(detail))
            if detail.code == PrivacyFcmpStateFailureCodeV1::FrontierMismatch
    ));

    let (unrelated_native, _, _) = fcmp_test_spendable_output_v1(103, 107, 109, 1, 113);
    let advanced = fixture
        .snapshot
        .with_fcmp_successor_for_test(&[model_fcmp_output(unrelated_native)]);
    let evicted = advanced.without_retained_root_for_test(
        statement.root_epoch,
        statement.output_set_root.history_commitment(),
    );
    assert!(matches!(
        verify_privacy_envelope_v1(
            &fixture.envelope,
            fixture.verification_context(Some(&evicted))
        ),
        Err(PrivacyVerificationErrorV1::FcmpState(detail))
            if detail.code == PrivacyFcmpStateFailureCodeV1::AnchorNotRetained
    ));

    let mut unknown_anchor = fixture.envelope.clone();
    let (other_native, _, _) = fcmp_test_spendable_output_v1(127, 131, 137, 1, 139);
    let other_root = build_fcmp_frontier_v1(&[other_native])
        .expect("other FCMP++ root")
        .root;
    let other_typed_root = PrivacyFcmpTreeRootV1 {
        layers: other_root.layers(),
        point: other_root.point(),
    };
    other_typed_root.validate().expect("typed other root");
    fcmp_statement_mut(&mut unknown_anchor).output_set_root = other_typed_root;
    refresh_statement_digest(&mut unknown_anchor);
    assert!(matches!(
        verify_privacy_envelope_v1(
            &unknown_anchor,
            fixture.verification_context(Some(&fixture.snapshot))
        ),
        Err(PrivacyVerificationErrorV1::FcmpState(detail))
            if detail.code == PrivacyFcmpStateFailureCodeV1::AnchorNotRetained
    ));
    assert_eq!(fixture.snapshot, pristine);
}

#[test]
fn fcmp_proof_balance_ciphertext_and_limits_fail_closed() {
    let fixture = fcmp_fixture();
    let pristine = fixture.snapshot.clone();

    let mut corrupt_proof = fixture.envelope.clone();
    let PrivacyProofV1::MoneroFcmpPlusPlusV1(proof) = &mut corrupt_proof.proof else {
        unreachable!("FCMP++ proof")
    };
    let middle = proof.bytes.len() / 2;
    proof.bytes[middle] ^= 1;
    assert!(matches!(
        verify_privacy_envelope_v1(
            &corrupt_proof,
            fixture.verification_context(Some(&fixture.snapshot))
        ),
        Err(PrivacyVerificationErrorV1::NativeFcmp(_))
    ));

    let mut corrupt_range_proof = fixture.envelope.clone();
    let PrivacyProofV1::MoneroFcmpPlusPlusV1(proof) = &mut corrupt_range_proof.proof else {
        unreachable!("FCMP++ proof")
    };
    let last = proof.bytes.len() - 1;
    proof.bytes[last] ^= 1;
    assert!(matches!(
        verify_privacy_envelope_v1(
            &corrupt_range_proof,
            fixture.verification_context(Some(&fixture.snapshot))
        ),
        Err(PrivacyVerificationErrorV1::NativeFcmp(_))
    ));

    let mut mismatching_output_count = fixture.envelope.clone();
    let PrivacyProofV1::MoneroFcmpPlusPlusV1(proof) = &mut mismatching_output_count.proof else {
        unreachable!("FCMP++ proof")
    };
    proof.bytes[6] = 1;
    assert!(matches!(
        verify_privacy_envelope_v1(
            &mismatching_output_count,
            fixture.verification_context(Some(&fixture.snapshot))
        ),
        Err(PrivacyVerificationErrorV1::NativeFcmp(_))
    ));

    let mut changed_commitment = fixture.envelope.clone();
    let statement = fcmp_statement_mut(&mut changed_commitment);
    statement.outputs[0].amount_commitment = fixture.initial_output.amount_commitment;
    statement.encrypted_outputs[0].output_id = statement.outputs[0].output_id();
    refresh_statement_digest(&mut changed_commitment);
    assert!(matches!(
        verify_privacy_envelope_v1(
            &changed_commitment,
            fixture.verification_context(Some(&fixture.snapshot))
        ),
        Err(PrivacyVerificationErrorV1::NativeFcmp(_))
    ));

    let mut omitted_output = fixture.envelope.clone();
    let statement = fcmp_statement_mut(&mut omitted_output);
    statement.outputs.pop();
    statement.encrypted_outputs.pop();
    refresh_statement_digest(&mut omitted_output);
    assert!(matches!(
        verify_privacy_envelope_v1(
            &omitted_output,
            fixture.verification_context(Some(&fixture.snapshot))
        ),
        Err(PrivacyVerificationErrorV1::NativeFcmp(_))
    ));

    let mut reordered = fixture.envelope.clone();
    let statement = fcmp_statement_mut(&mut reordered);
    statement.outputs.swap(0, 1);
    statement.encrypted_outputs.swap(0, 1);
    refresh_statement_digest(&mut reordered);
    assert!(matches!(
        verify_privacy_envelope_v1(
            &reordered,
            fixture.verification_context(Some(&fixture.snapshot))
        ),
        Err(PrivacyVerificationErrorV1::NativeFcmp(_))
    ));

    let mut changed_intent = fixture.envelope.clone();
    fcmp_statement_mut(&mut changed_intent)
        .context
        .transaction_intent_digest
        .0[0] ^= 1;
    refresh_statement_digest(&mut changed_intent);
    assert!(matches!(
        verify_privacy_envelope_v1(
            &changed_intent,
            fixture.verification_context(Some(&fixture.snapshot))
        ),
        Err(PrivacyVerificationErrorV1::NativeFcmp(_))
    ));

    let mut tampered_ciphertext = fixture.envelope.clone();
    fcmp_statement_mut(&mut tampered_ciphertext).encrypted_outputs[0].ciphertext[40] ^= 1;
    refresh_statement_digest(&mut tampered_ciphertext);
    assert!(matches!(
        verify_privacy_envelope_v1(
            &tampered_ciphertext,
            fixture.verification_context(Some(&fixture.snapshot))
        ),
        Err(PrivacyVerificationErrorV1::NativeFcmp(_))
    ));
    let mut invalid_codec = fixture.envelope.clone();
    fcmp_statement_mut(&mut invalid_codec).encrypted_outputs[0].ciphertext[0] ^= 1;
    refresh_statement_digest(&mut invalid_codec);
    assert!(matches!(
        verify_privacy_envelope_v1(
            &invalid_codec,
            fixture.verification_context(Some(&fixture.snapshot))
        ),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));
    let mut invalid_ephemeral = fixture.envelope.clone();
    fcmp_statement_mut(&mut invalid_ephemeral).encrypted_outputs[0].ephemeral_public_key =
        PrivacyEncryptionKeyV1::new([u8::MAX; 32]);
    refresh_statement_digest(&mut invalid_ephemeral);
    assert!(matches!(
        verify_privacy_envelope_v1(
            &invalid_ephemeral,
            fixture.verification_context(Some(&fixture.snapshot))
        ),
        Err(PrivacyVerificationErrorV1::NativeFcmp(_))
    ));

    let mut duplicate_output = fixture.envelope.clone();
    let statement = fcmp_statement_mut(&mut duplicate_output);
    statement.outputs[1] = statement.outputs[0];
    statement.encrypted_outputs[1].output_id = statement.outputs[0].output_id();
    refresh_statement_digest(&mut duplicate_output);
    assert!(matches!(
        verify_privacy_envelope_v1(
            &duplicate_output,
            fixture.verification_context(Some(&fixture.snapshot))
        ),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));

    let mut too_many_inputs = fixture.envelope.clone();
    let statement = fcmp_statement_mut(&mut too_many_inputs);
    for multiple in [149_u64, 151] {
        let mut input = statement.inputs[0];
        input.pseudo_out = (curve25519_dalek::constants::ED25519_BASEPOINT_POINT
            * curve25519_dalek::scalar::Scalar::from(multiple))
        .compress()
        .to_bytes();
        input.key_image = PrivacyFcmpKeyImageV1::new(
            (curve25519_dalek::constants::ED25519_BASEPOINT_POINT
                * curve25519_dalek::scalar::Scalar::from(multiple + 1))
            .compress()
            .to_bytes(),
        );
        statement.inputs.push(input);
    }
    refresh_statement_digest(&mut too_many_inputs);
    assert!(matches!(
        verify_privacy_envelope_v1(
            &too_many_inputs,
            fixture.verification_context(Some(&fixture.snapshot))
        ),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));
    assert_eq!(fixture.snapshot, pristine);
}

#[test]
fn fcmp_runtime_context_and_every_public_input_component_are_proof_bound() {
    let fixture = fcmp_fixture();
    let input_mutations: [fn(&mut PrivacyFcmpInputPublicV1); 5] = [
        |input| input.output_key_tilde = input.linking_tag_generator_tilde,
        |input| input.linking_tag_generator_tilde = input.rerandomization_commitment,
        |input| input.rerandomization_commitment = input.output_key_tilde,
        |input| input.pseudo_out = input.output_key_tilde,
        |input| input.key_image = PrivacyFcmpKeyImageV1::new(input.output_key_tilde),
    ];
    for mutate in input_mutations {
        let mut changed = fixture.envelope.clone();
        mutate(&mut fcmp_statement_mut(&mut changed).inputs[0]);
        refresh_statement_digest(&mut changed);
        assert!(
            matches!(
                verify_privacy_envelope_v1(
                    &changed,
                    fixture.verification_context(Some(&fixture.snapshot))
                ),
                Err(PrivacyVerificationErrorV1::NativeFcmp(_))
            ),
            "every authoritative O~/I~/R/C~/L component must be proof bound"
        );
    }

    let statement_mutations: [(&str, fn(&mut MoneroFcmpPlusPlusStatementV1)); 4] = [
        ("output key", |statement| {
            statement.outputs[0].output_key = statement.outputs[1].output_key;
            statement.encrypted_outputs[0].output_id = statement.outputs[0].output_id();
        }),
        ("linking-tag generator", |statement| {
            statement.outputs[0].linking_tag_generator = statement.outputs[1].linking_tag_generator;
            statement.encrypted_outputs[0].output_id = statement.outputs[0].output_id();
        }),
        ("valid recipient", |statement| {
            statement.encrypted_outputs[0].recipient = statement.encrypted_outputs[1].recipient;
        }),
        ("valid ephemeral key", |statement| {
            statement.encrypted_outputs[0].ephemeral_public_key =
                statement.encrypted_outputs[1].ephemeral_public_key;
        }),
    ];
    for (label, mutate) in statement_mutations {
        let mut changed = fixture.envelope.clone();
        mutate(fcmp_statement_mut(&mut changed));
        refresh_statement_digest(&mut changed);
        assert!(
            matches!(
                verify_privacy_envelope_v1(
                    &changed,
                    fixture.verification_context(Some(&fixture.snapshot))
                ),
                Err(PrivacyVerificationErrorV1::NativeFcmp(_))
            ),
            "FCMP++ proof accepted a structurally valid {label} substitution"
        );
    }

    let other_chain = ChainId::from("taira-privacy-fcmp-replay");
    let mut cross_chain = fixture.envelope.clone();
    fcmp_statement_mut(&mut cross_chain).context.chain_id = other_chain.clone();
    refresh_statement_digest(&mut cross_chain);
    let mut cross_chain_context = fixture.verification_context(Some(&fixture.snapshot));
    cross_chain_context.chain_id = &other_chain;
    assert!(matches!(
        verify_privacy_envelope_v1(&cross_chain, cross_chain_context),
        Err(PrivacyVerificationErrorV1::NativeFcmp(_))
    ));

    let mut other_action = fixture.envelope.clone();
    fcmp_statement_mut(&mut other_action).context.action_index = 1;
    refresh_statement_digest(&mut other_action);
    let mut other_action_context = fixture.verification_context(Some(&fixture.snapshot));
    other_action_context.expected_action_index = 1;
    let action_error = verify_privacy_envelope_v1(&other_action, other_action_context)
        .expect_err("the first-release Taira action limit admits only index zero");
    assert!(
        matches!(
            &action_error,
            PrivacyVerificationErrorV1::Envelope(detail)
                if matches!(
                    detail.source,
                    PrivacyProofEnvelopeValidationError::Statement(
                        PrivacyStatementValidationError::ActionIndexOutOfBounds {
                            index: 1,
                            max_actions: 1,
                        }
                    )
                )
        ),
        "unexpected canonical action-index rejection: {action_error:?}"
    );

    // The Taira limit makes a second canonical action index impossible,
    // so exercise the lower native binding directly. This distinguishes
    // fail-closed envelope ordering from an accidentally unbound FCMP
    // transcript field.
    let mut replay_context = fixture.verification_context(Some(&fixture.snapshot));
    replay_context.expected_action_index = 1;
    let replay_runtime_context = fcmp_runtime_context_hash_v1(&fixture.envelope, &replay_context)
        .expect("alternate action index hashes canonically");
    let PrivacyStatementV1::MoneroFcmpPlusPlusV1(statement) = &fixture.envelope.statement else {
        unreachable!("FCMP++ fixture")
    };
    let native_root = FcmpTreeRootV1::new(
        statement.output_set_root.layers,
        statement.output_set_root.point,
    )
    .expect("fixture root");
    let native_inputs = statement
        .inputs
        .iter()
        .map(|input| {
            FcmpProofInputPublicV1::new(
                input.output_key_tilde,
                input.linking_tag_generator_tilde,
                input.rerandomization_commitment,
                input.pseudo_out,
                input.key_image.into_bytes(),
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .expect("fixture public inputs");
    let native_outputs = statement
        .outputs
        .iter()
        .map(|output| {
            FcmpOutputTupleV1::new(
                output.output_key,
                output.linking_tag_generator,
                output.amount_commitment,
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .expect("fixture outputs");
    let PrivacyProofV1::MoneroFcmpPlusPlusV1(proof) = &fixture.envelope.proof else {
        unreachable!("FCMP++ fixture proof")
    };
    let native_error = verify_fcmp_transaction_v1(
        replay_runtime_context,
        proof.as_bytes(),
        &native_inputs,
        &native_outputs,
        native_root,
    )
    .expect_err("native FCMP++ proof must bind the action-index runtime context");
    assert!(
        !matches!(native_error, FcmpNativeErrorV1::ProofHeaderMismatch),
        "action-index replay reached only a structural mismatch instead of a proof equation: \
             {native_error:?}"
    );

    let mut other_genesis_context = fixture.verification_context(Some(&fixture.snapshot));
    other_genesis_context.genesis_hash[0] ^= 1;
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, other_genesis_context),
        Err(PrivacyVerificationErrorV1::NativeFcmp(_))
    ));
}

#[test]
fn context_chain_action_and_genesis_are_fail_closed() {
    let (envelope, activation, chain_id) = valid_envelope();

    let other_chain = ChainId::from("wrong-chain");
    let error =
        verify_privacy_envelope_v1(&envelope, verification_context(&activation, &other_chain))
            .expect_err("wrong chain");
    assert!(matches!(
        error,
        PrivacyVerificationErrorV1::Context(detail)
            if detail.code == PrivacyVerificationContextFailureCodeV1::ChainIdMismatch
    ));

    let mut context = verification_context(&activation, &chain_id);
    context.expected_action_index = 1;
    let error = verify_privacy_envelope_v1(&envelope, context).expect_err("wrong action index");
    assert!(matches!(
        error,
        PrivacyVerificationErrorV1::Context(detail)
            if detail.code == PrivacyVerificationContextFailureCodeV1::ActionIndexMismatch
    ));

    let mut context = verification_context(&activation, &chain_id);
    context.genesis_hash = [0; 32];
    let error = verify_privacy_envelope_v1(&envelope, context).expect_err("zero genesis");
    assert!(matches!(
        error,
        PrivacyVerificationErrorV1::Context(detail)
            if detail.code == PrivacyVerificationContextFailureCodeV1::ZeroGenesisHash
    ));
}

#[test]
fn admission_failure_precedence_is_activation_then_envelope_then_context() {
    let (envelope, activation, _) = valid_envelope();
    let wrong_chain = ChainId::from("wrong-precedence-chain");

    let mut malformed_envelope = envelope.clone();
    malformed_envelope.proof =
        PrivacyProofV1::ZkAcePqAuthorizationV0(envelope.proof.bytes().clone());

    let mut altered_activation = activation.clone();
    altered_activation.verifier_digest.0[0] ^= 1;
    let mut all_invalid_context = verification_context(&altered_activation, &wrong_chain);
    all_invalid_context.genesis_hash = [0; 32];
    all_invalid_context.expected_action_index = 1;
    assert!(matches!(
        verify_privacy_envelope_v1(&malformed_envelope, all_invalid_context),
        Err(PrivacyVerificationErrorV1::CompiledActivation(_))
    ));

    let mut envelope_and_context_invalid = verification_context(&activation, &wrong_chain);
    envelope_and_context_invalid.genesis_hash = [0; 32];
    envelope_and_context_invalid.expected_action_index = 1;
    assert!(matches!(
        verify_privacy_envelope_v1(&malformed_envelope, envelope_and_context_invalid),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));

    let mut context_only_invalid = verification_context(&activation, &wrong_chain);
    context_only_invalid.genesis_hash = [0; 32];
    context_only_invalid.expected_action_index = 1;
    assert!(matches!(
        verify_privacy_envelope_v1(&envelope, context_only_invalid),
        Err(PrivacyVerificationErrorV1::Context(detail))
            if detail.code == PrivacyVerificationContextFailureCodeV1::ZeroGenesisHash
    ));
}

#[test]
fn altered_activation_statement_and_proof_are_rejected() {
    let (envelope, activation, chain_id) = valid_envelope();

    let mut altered_activation = activation;
    altered_activation.verifier_digest.0[0] ^= 1;
    assert!(matches!(
        verify_privacy_envelope_v1(
            &envelope,
            verification_context(&altered_activation, &chain_id)
        ),
        Err(PrivacyVerificationErrorV1::CompiledActivation(_))
    ));

    let mut altered_statement = envelope.clone();
    let PrivacyStatementV1::VeRangeTransparentRangeV1(statement) = &mut altered_statement.statement
    else {
        unreachable!("fixture")
    };
    statement.value_commitments[0] = PrivacyP256PointV1::new([0xFF; 33]);
    altered_statement.statement_digest = altered_statement
        .statement
        .digest()
        .expect("changed digest");
    assert!(matches!(
        verify_privacy_envelope_v1(
            &altered_statement,
            verification_context(&activation, &chain_id)
        ),
        Err(PrivacyVerificationErrorV1::NativeVeRange(_))
    ));

    let mut altered_proof = envelope.clone();
    let PrivacyProofV1::VeRangeTransparentRangeV1(proof) = &mut altered_proof.proof else {
        unreachable!("fixture")
    };
    let last = proof.bytes.last_mut().expect("proof is non-empty");
    *last ^= 1;
    assert!(matches!(
        verify_privacy_envelope_v1(&altered_proof, verification_context(&activation, &chain_id)),
        Err(PrivacyVerificationErrorV1::NativeVeRange(_))
    ));

    let mut context = verification_context(&activation, &chain_id);
    context.genesis_hash[0] ^= 1;
    assert!(matches!(
        verify_privacy_envelope_v1(&envelope, context),
        Err(PrivacyVerificationErrorV1::NativeVeRange(_))
    ));
}

#[test]
fn proof_wire_rejects_truncation_extensions_and_single_byte_malleation() {
    let (envelope, activation, chain_id) = valid_envelope();
    let PrivacyProofV1::VeRangeTransparentRangeV1(proof) = &envelope.proof else {
        unreachable!("VeRange fixture")
    };
    let proof_len = proof.bytes.len();
    assert!(proof_len > 8, "fixture must exercise a structured proof");

    for length in [0, 1, proof_len / 3, proof_len / 2, proof_len - 1] {
        let mut candidate = envelope.clone();
        let PrivacyProofV1::VeRangeTransparentRangeV1(bytes) = &mut candidate.proof else {
            unreachable!("VeRange fixture")
        };
        bytes.bytes.truncate(length);
        assert_rejected(
            &candidate,
            &activation,
            &chain_id,
            &format!("truncated-{length}"),
        );
    }

    for suffix in [&[0_u8][..], &[0xFF][..], &[0x00, 0xFF][..]] {
        let mut candidate = envelope.clone();
        let PrivacyProofV1::VeRangeTransparentRangeV1(bytes) = &mut candidate.proof else {
            unreachable!("VeRange fixture")
        };
        bytes.bytes.extend_from_slice(suffix);
        assert_rejected(
            &candidate,
            &activation,
            &chain_id,
            &format!("trailing-{}", suffix.len()),
        );
    }

    for offset in [0, 1, proof_len / 3, proof_len / 2, proof_len - 1] {
        let mut candidate = envelope.clone();
        let PrivacyProofV1::VeRangeTransparentRangeV1(bytes) = &mut candidate.proof else {
            unreachable!("VeRange fixture")
        };
        bytes.bytes[offset] ^= 0x80;
        assert_rejected(
            &candidate,
            &activation,
            &chain_id,
            &format!("bit-flip-{offset}"),
        );
    }

    let mut all_zero = envelope.clone();
    let PrivacyProofV1::VeRangeTransparentRangeV1(bytes) = &mut all_zero.proof else {
        unreachable!("VeRange fixture")
    };
    bytes.bytes.fill(0);
    assert_rejected(&all_zero, &activation, &chain_id, "all-zero-proof");
}

#[test]
fn statement_shape_order_and_public_inputs_are_cryptographically_bound() {
    let (envelope, activation, chain_id) = valid_envelope();

    let mut empty = envelope.clone();
    let statement = verange_statement_mut(&mut empty);
    statement.value_commitments.clear();
    statement.aggregation_count = 0;
    refresh_statement_digest(&mut empty);
    assert_rejected(&empty, &activation, &chain_id, "empty-batch");

    let mut count_mismatch = envelope.clone();
    verange_statement_mut(&mut count_mismatch).aggregation_count = 1;
    refresh_statement_digest(&mut count_mismatch);
    assert_rejected(
        &count_mismatch,
        &activation,
        &chain_id,
        "aggregation-count-mismatch",
    );

    let mut duplicate = envelope.clone();
    let statement = verange_statement_mut(&mut duplicate);
    statement.value_commitments[1] = statement.value_commitments[0];
    refresh_statement_digest(&mut duplicate);
    assert_rejected(&duplicate, &activation, &chain_id, "duplicate-commitment");

    let mut reordered = envelope.clone();
    verange_statement_mut(&mut reordered)
        .value_commitments
        .swap(0, 1);
    refresh_statement_digest(&mut reordered);
    assert_rejected(&reordered, &activation, &chain_id, "reordered-commitments");

    let mut changed_policy = envelope.clone();
    verange_statement_mut(&mut changed_policy).policy_id = PrivacyPolicyIdV1::new([0xA3; 32]);
    refresh_statement_digest(&mut changed_policy);
    assert_rejected(&changed_policy, &activation, &chain_id, "changed-policy");

    let mut changed_asset = envelope.clone();
    verange_statement_mut(&mut changed_asset).asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("privacy", "universal").expect("domain"),
        Name::from_str("other_asset").expect("name"),
    );
    refresh_statement_digest(&mut changed_asset);
    assert_rejected(&changed_asset, &activation, &chain_id, "changed-asset");

    let mut changed_profile = envelope.clone();
    verange_statement_mut(&mut changed_profile).bit_length = PrivacyVeRangeBitLengthV1::Bits64;
    refresh_statement_digest(&mut changed_profile);
    assert_rejected(
        &changed_profile,
        &activation,
        &chain_id,
        "changed-bit-length",
    );
}

#[test]
fn governance_lifecycle_and_transcript_context_cannot_be_replayed() {
    let (envelope, activation, chain_id) = valid_envelope();

    let mut proposed = activation;
    proposed.lifecycle = PrivacyProtocolLifecycleV1::Proposed(PrivacyProposedLifecycleV1 {
        proposed_at_height: 1,
        activate_at_height: 20,
    });
    assert!(matches!(
        verify_privacy_envelope_v1(
            &envelope,
            verification_context(&proposed, &chain_id)
        ),
        Err(PrivacyVerificationErrorV1::Envelope(detail))
            if matches!(
                detail.source,
                PrivacyProofEnvelopeValidationError::ActivationNotActive
            )
    ));

    let mut future = activation;
    let PrivacyProtocolLifecycleV1::Active(ref mut active) = future.lifecycle else {
        unreachable!("active fixture")
    };
    active.state_since_height = 11;
    assert!(matches!(
        verify_privacy_envelope_v1(
            &envelope,
            verification_context(&future, &chain_id)
        ),
        Err(PrivacyVerificationErrorV1::Envelope(detail))
            if matches!(
                detail.source,
                PrivacyProofEnvelopeValidationError::ActivationNotEffective {
                    current_height: 10,
                    effective_height: 11,
                }
            )
    ));

    let replay_chain = ChainId::from("taira-privacy-replay");
    let mut replayed = envelope.clone();
    verange_statement_mut(&mut replayed).context.chain_id = replay_chain.clone();
    refresh_statement_digest(&mut replayed);
    assert!(matches!(
        verify_privacy_envelope_v1(&replayed, verification_context(&activation, &replay_chain)),
        Err(PrivacyVerificationErrorV1::NativeVeRange(_))
    ));

    let mut replayed = envelope.clone();
    verange_statement_mut(&mut replayed).context.action_index = 1;
    refresh_statement_digest(&mut replayed);
    let mut context = verification_context(&activation, &chain_id);
    context.expected_action_index = 1;
    assert!(matches!(
        verify_privacy_envelope_v1(&replayed, context),
        Err(PrivacyVerificationErrorV1::Envelope(_))
            | Err(PrivacyVerificationErrorV1::NativeVeRange(_))
    ));
}

#[test]
fn jindo_runtime_verification_is_non_mutating_and_honors_the_authoritative_proof_cap() {
    let fixture = jindo_fixture();
    let PrivacyProofV1::IrohaJindoPolynomialCommitmentV0(proof) = &fixture.envelope.proof else {
        unreachable!("Jindo fixture")
    };
    assert_eq!(proof.as_bytes().len(), JINDO_NATIVE_PROOF_BYTES_V1);

    let effects = verify_privacy_envelope_v1(
        &fixture.envelope,
        fixture.verification_context(&TEST_CONSENSUS_LIMITS),
    )
    .expect("valid native Jindo proof");
    assert_eq!(
        effects.protocol_id(),
        PrivacyProtocolIdV1::IrohaJindoPolynomialCommitmentV0
    );
    assert_eq!(
        effects.statement_digest(),
        fixture.envelope.statement_digest
    );
    assert_eq!(effects.action_index(), 0);
    assert_eq!(effects.ledger(), &VerifiedPrivacyLedgerEffectsV1::None);

    let proof_len = u32::try_from(proof.as_bytes().len()).expect("Jindo proof length fits u32");
    let mut exact_limit = TEST_CONSENSUS_LIMITS;
    exact_limit.max_proof_bytes_per_action = proof_len;
    verify_privacy_envelope_v1(
        &fixture.envelope,
        fixture.verification_context(&exact_limit),
    )
    .expect("exact proof-byte boundary is admitted");

    let mut one_byte_below = exact_limit;
    one_byte_below.max_proof_bytes_per_action = proof_len - 1;
    assert!(matches!(
        verify_privacy_envelope_v1(
            &fixture.envelope,
            fixture.verification_context(&one_byte_below)
        ),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));
}

#[test]
fn vega_runtime_dispatches_to_the_native_verifier_and_enforces_its_tighter_cap() {
    let (envelope, activation, chain_id, issuer_record) = vega_invalid_proof_fixture();
    let context = vega_verification_context(&activation, &chain_id, &issuer_record);
    assert!(matches!(
        verify_privacy_envelope_v1(&envelope, context),
        Err(PrivacyVerificationErrorV1::NativeVega(_))
    ));

    let mut oversized = envelope.clone();
    oversized.proof = PrivacyProofV1::VegaExistingCredentialZkV0(PrivacyProofBytesV1::new(vec![
                0x51;
                MAX_VEGA_PROOF_BYTES_V1
                    + 1
            ]));
    let context = vega_verification_context(&activation, &chain_id, &issuer_record);
    assert!(matches!(
        verify_privacy_envelope_v1(&oversized, context),
        Err(PrivacyVerificationErrorV1::NativeVega(_))
    ));

    for bytes in [Vec::new(), vec![0; 1], vec![0; 32]] {
        let mut malformed = envelope.clone();
        malformed.proof =
            PrivacyProofV1::VegaExistingCredentialZkV0(PrivacyProofBytesV1::new(bytes));
        let context = vega_verification_context(&activation, &chain_id, &issuer_record);
        assert!(matches!(
            verify_privacy_envelope_v1(&malformed, context),
            Err(PrivacyVerificationErrorV1::Envelope(_))
        ));
    }
}

#[test]
fn vega_rejects_missing_revoked_stale_substituted_and_corrupt_issuer_state_before_proof() {
    let (envelope, activation, chain_id, issuer_record) = vega_invalid_proof_fixture();

    let context = verification_context(&activation, &chain_id);
    assert!(matches!(
        verify_privacy_envelope_v1(&envelope, context),
        Err(PrivacyVerificationErrorV1::VegaState(detail))
            if detail.code == PrivacyVegaStateFailureCodeV1::MissingTrustedIssuer
    ));

    let mut unknown = envelope.clone();
    vega_statement_mut(&mut unknown).issuer_id = PrivacyIssuerIdV1::new([0x42; 32]);
    refresh_statement_digest(&mut unknown);
    let context = verification_context(&activation, &chain_id);
    assert!(matches!(
        verify_privacy_envelope_v1(&unknown, context),
        Err(PrivacyVerificationErrorV1::VegaState(detail))
            if detail.code == PrivacyVegaStateFailureCodeV1::MissingTrustedIssuer
    ));

    let revoked = PrivacyVegaIssuerRecordV1::new(
        issuer_record.issuer_id,
        issuer_record.record_epoch + 1,
        issuer_record.issuer_public_key,
        issuer_record.document_type,
        issuer_record.namespace,
        issuer_record.digest_algorithm,
        issuer_record.issuer_authentication_algorithm,
        issuer_record.device_authentication_algorithm,
        Some(issuer_record.record_digest),
        PrivacyVegaIssuerRecordLifecycleV1::Revoked,
    )
    .expect("canonical terminal Vega issuer record");
    let context = vega_verification_context(&activation, &chain_id, &revoked);
    assert!(matches!(
        verify_privacy_envelope_v1(&envelope, context),
        Err(PrivacyVerificationErrorV1::VegaState(detail))
            if detail.code == PrivacyVegaStateFailureCodeV1::IssuerRevoked
    ));

    let mut stale_epoch = envelope.clone();
    vega_statement_mut(&mut stale_epoch).issuer_record_epoch += 1;
    refresh_statement_digest(&mut stale_epoch);
    let context = vega_verification_context(&activation, &chain_id, &issuer_record);
    assert!(matches!(
        verify_privacy_envelope_v1(&stale_epoch, context),
        Err(PrivacyVerificationErrorV1::VegaState(detail))
            if detail.code == PrivacyVegaStateFailureCodeV1::IssuerEpochMismatch
    ));

    let mut wrong_digest = envelope.clone();
    vega_statement_mut(&mut wrong_digest).issuer_record_digest.0[0] ^= 1;
    refresh_statement_digest(&mut wrong_digest);
    let context = vega_verification_context(&activation, &chain_id, &issuer_record);
    assert!(matches!(
        verify_privacy_envelope_v1(&wrong_digest, context),
        Err(PrivacyVerificationErrorV1::VegaState(detail))
            if detail.code == PrivacyVegaStateFailureCodeV1::IssuerRecordDigestMismatch
    ));

    let mut wrong_key = envelope.clone();
    vega_statement_mut(&mut wrong_key).issuer_public_key.0[0] ^= 1;
    refresh_statement_digest(&mut wrong_key);
    let context = vega_verification_context(&activation, &chain_id, &issuer_record);
    assert!(matches!(
        verify_privacy_envelope_v1(&wrong_key, context),
        Err(PrivacyVerificationErrorV1::VegaState(detail))
            if detail.code == PrivacyVegaStateFailureCodeV1::IssuerPublicKeyMismatch
    ));

    let mut corrupt = issuer_record;
    corrupt.record_digest.0[0] ^= 1;
    let context = vega_verification_context(&activation, &chain_id, &corrupt);
    assert!(matches!(
        verify_privacy_envelope_v1(&envelope, context),
        Err(PrivacyVerificationErrorV1::VegaState(detail))
            if detail.code == PrivacyVegaStateFailureCodeV1::InvalidTrustedIssuer
    ));
}

#[test]
fn vega_runtime_rejects_time_device_genesis_suite_and_governance_replay() {
    let (envelope, activation, chain_id, issuer_record) = vega_invalid_proof_fixture();

    for timestamp in [
        VEGA_TRUSTED_TIMESTAMP_MS - 86_400_000,
        VEGA_TRUSTED_TIMESTAMP_MS + 86_400_000,
    ] {
        let mut context = vega_verification_context(&activation, &chain_id, &issuer_record);
        context.block_timestamp_ms = timestamp;
        assert!(matches!(
            verify_privacy_envelope_v1(&envelope, context),
            Err(PrivacyVerificationErrorV1::NativeVega(_))
        ));
    }

    let mut changed_device = envelope.clone();
    vega_statement_mut(&mut changed_device)
        .device_authentication_digest
        .0[0] ^= 1;
    refresh_statement_digest(&mut changed_device);
    let context = vega_verification_context(&activation, &chain_id, &issuer_record);
    assert!(matches!(
        verify_privacy_envelope_v1(&changed_device, context),
        Err(PrivacyVerificationErrorV1::NativeVega(_))
    ));

    let mut replayed_intent = envelope.clone();
    vega_statement_mut(&mut replayed_intent)
        .context
        .transaction_intent_digest
        .0[0] ^= 1;
    refresh_statement_digest(&mut replayed_intent);
    let context = vega_verification_context(&activation, &chain_id, &issuer_record);
    assert!(matches!(
        verify_privacy_envelope_v1(&replayed_intent, context),
        Err(PrivacyVerificationErrorV1::NativeVega(detail))
            if detail.source == VegaMdlError::DeviceAuthenticationDigestMismatch
    ));

    let mut changed_genesis = vega_verification_context(&activation, &chain_id, &issuer_record);
    changed_genesis.genesis_hash[0] ^= 1;
    assert!(matches!(
        verify_privacy_envelope_v1(&envelope, changed_genesis),
        Err(PrivacyVerificationErrorV1::NativeVega(_))
    ));

    let mut cross_suite = envelope.clone();
    cross_suite.proof =
        PrivacyProofV1::VeRangeTransparentRangeV1(PrivacyProofBytesV1::new(vec![0x51]));
    let context = vega_verification_context(&activation, &chain_id, &issuer_record);
    assert!(matches!(
        verify_privacy_envelope_v1(&cross_suite, context),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));

    let mut altered_activation = activation;
    altered_activation.verifier_digest.0[0] ^= 1;
    let context = vega_verification_context(&altered_activation, &chain_id, &issuer_record);
    assert!(matches!(
        verify_privacy_envelope_v1(&envelope, context),
        Err(PrivacyVerificationErrorV1::CompiledActivation(_))
    ));
}

#[test]
fn jindo_wire_rejects_truncation_extension_cross_suite_and_relation_malleation() {
    let fixture = jindo_fixture();
    let PrivacyProofV1::IrohaJindoPolynomialCommitmentV0(valid_proof) = &fixture.envelope.proof
    else {
        unreachable!("Jindo fixture")
    };
    let proof_len = valid_proof.as_bytes().len();

    for length in [1, proof_len / 2, proof_len - 1] {
        let mut candidate = fixture.envelope.clone();
        let PrivacyProofV1::IrohaJindoPolynomialCommitmentV0(bytes) = &mut candidate.proof else {
            unreachable!("Jindo fixture")
        };
        bytes.bytes.truncate(length);
        assert_native_jindo_rejected(
            &candidate,
            fixture.verification_context(&TEST_CONSENSUS_LIMITS),
            &format!("truncated-{length}"),
        );
    }

    for suffix in [&[0_u8][..], &[0xff][..], &[0, 0xff][..]] {
        let mut candidate = fixture.envelope.clone();
        let PrivacyProofV1::IrohaJindoPolynomialCommitmentV0(bytes) = &mut candidate.proof else {
            unreachable!("Jindo fixture")
        };
        bytes.bytes.extend_from_slice(suffix);
        assert_native_jindo_rejected(
            &candidate,
            fixture.verification_context(&TEST_CONSENSUS_LIMITS),
            &format!("trailing-{}", suffix.len()),
        );
    }

    for offset in [0, proof_len / 3, proof_len / 2, proof_len - 1] {
        let mut candidate = fixture.envelope.clone();
        let PrivacyProofV1::IrohaJindoPolynomialCommitmentV0(bytes) = &mut candidate.proof else {
            unreachable!("Jindo fixture")
        };
        bytes.bytes[offset] ^= 0x80;
        assert_native_jindo_rejected(
            &candidate,
            fixture.verification_context(&TEST_CONSENSUS_LIMITS),
            &format!("bit-flip-{offset}"),
        );
    }

    let mut empty = fixture.envelope.clone();
    empty.proof =
        PrivacyProofV1::IrohaJindoPolynomialCommitmentV0(PrivacyProofBytesV1::new(Vec::new()));
    assert!(matches!(
        verify_privacy_envelope_v1(&empty, fixture.verification_context(&TEST_CONSENSUS_LIMITS)),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));

    let mut all_zero = fixture.envelope.clone();
    all_zero.proof =
        PrivacyProofV1::IrohaJindoPolynomialCommitmentV0(PrivacyProofBytesV1::new(vec![
            0;
            proof_len
        ]));
    assert!(matches!(
        verify_privacy_envelope_v1(
            &all_zero,
            fixture.verification_context(&TEST_CONSENSUS_LIMITS)
        ),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));

    let mut cross_suite = fixture.envelope.clone();
    cross_suite.proof = PrivacyProofV1::VeRangeTransparentRangeV1(PrivacyProofBytesV1::new(
        valid_proof.as_bytes().to_vec(),
    ));
    assert!(matches!(
        verify_privacy_envelope_v1(
            &cross_suite,
            fixture.verification_context(&TEST_CONSENSUS_LIMITS)
        ),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));
}

#[test]
fn jindo_transcript_rejects_intent_statement_chain_genesis_action_and_governance_replay() {
    let fixture = jindo_fixture();

    let mut stale_digest = fixture.envelope.clone();
    jindo_statement_mut(&mut stale_digest).claimed_evaluations[0] = jindo_field(17);
    assert!(matches!(
        verify_privacy_envelope_v1(
            &stale_digest,
            fixture.verification_context(&TEST_CONSENSUS_LIMITS)
        ),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));

    let mut changed_intent = fixture.envelope.clone();
    jindo_statement_mut(&mut changed_intent)
        .context
        .transaction_intent_digest = PrivacyTransactionIntentDigestV1::new([0xd3; 32]);
    refresh_statement_digest(&mut changed_intent);
    assert_native_jindo_rejected(
        &changed_intent,
        fixture.verification_context(&TEST_CONSENSUS_LIMITS),
        "transaction-intent replay",
    );

    let mut changed_point = fixture.envelope.clone();
    jindo_statement_mut(&mut changed_point).evaluation_point = jindo_field(19);
    refresh_statement_digest(&mut changed_point);
    assert_native_jindo_rejected(
        &changed_point,
        fixture.verification_context(&TEST_CONSENSUS_LIMITS),
        "evaluation-point mutation",
    );

    let mut changed_claim = fixture.envelope.clone();
    jindo_statement_mut(&mut changed_claim).claimed_evaluations[0] = jindo_field(23);
    refresh_statement_digest(&mut changed_claim);
    assert_native_jindo_rejected(
        &changed_claim,
        fixture.verification_context(&TEST_CONSENSUS_LIMITS),
        "claimed-evaluation mutation",
    );

    let mut changed_commitment = fixture.envelope.clone();
    let coefficient_bytes =
        &mut jindo_statement_mut(&mut changed_commitment).polynomial_commitments[0].encoding[..4];
    let coefficient = i32::from_le_bytes(
        coefficient_bytes
            .try_into()
            .expect("fixed coefficient width"),
    );
    let replacement = if coefficient == IROHA_JINDO_MAX_ROUNDED_COMMITMENT_COEFFICIENT_V1 {
        coefficient - 1
    } else {
        coefficient + 1
    };
    coefficient_bytes.copy_from_slice(&replacement.to_le_bytes());
    refresh_statement_digest(&mut changed_commitment);
    assert_native_jindo_rejected(
        &changed_commitment,
        fixture.verification_context(&TEST_CONSENSUS_LIMITS),
        "commitment mutation",
    );

    let replay_chain = ChainId::from("taira-privacy-jindo-replay");
    let mut changed_chain = fixture.envelope.clone();
    jindo_statement_mut(&mut changed_chain).context.chain_id = replay_chain.clone();
    refresh_statement_digest(&mut changed_chain);
    let mut replay_context = fixture.verification_context(&TEST_CONSENSUS_LIMITS);
    replay_context.chain_id = &replay_chain;
    assert_native_jindo_rejected(&changed_chain, replay_context, "cross-chain replay");

    let mut changed_genesis_context = fixture.verification_context(&TEST_CONSENSUS_LIMITS);
    changed_genesis_context.genesis_hash[0] ^= 1;
    assert_native_jindo_rejected(
        &fixture.envelope,
        changed_genesis_context,
        "cross-genesis replay",
    );

    let mut changed_action = fixture.envelope.clone();
    jindo_statement_mut(&mut changed_action)
        .context
        .action_index = 1;
    refresh_statement_digest(&mut changed_action);
    let mut action_context = fixture.verification_context(&TEST_CONSENSUS_LIMITS);
    action_context.expected_action_index = 1;
    assert!(matches!(
        verify_privacy_envelope_v1(&changed_action, action_context),
        Err(PrivacyVerificationErrorV1::Envelope(_))
            | Err(PrivacyVerificationErrorV1::NativeJindo(_))
    ));

    let governed_mutations: [fn(&mut PrivacyProofEnvelopeV1); 5] = [
        |value| value.parameter_id.0[0] ^= 1,
        |value| value.parameter_digest.0[0] ^= 1,
        |value| value.verifier_digest.0[0] ^= 1,
        |value| value.statement_schema_digest.0[0] ^= 1,
        |value| value.engine_manifest_digest.0[0] ^= 1,
    ];
    for mutate in governed_mutations {
        let mut candidate = fixture.envelope.clone();
        mutate(&mut candidate);
        assert!(matches!(
            verify_privacy_envelope_v1(
                &candidate,
                fixture.verification_context(&TEST_CONSENSUS_LIMITS)
            ),
            Err(PrivacyVerificationErrorV1::Envelope(_))
        ));
    }

    let mut altered_activation = fixture.activation;
    altered_activation.verifier_digest.0[0] ^= 1;
    let mut context = fixture.verification_context(&TEST_CONSENSUS_LIMITS);
    context.activation = &altered_activation;
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, context),
        Err(PrivacyVerificationErrorV1::CompiledActivation(_))
    ));
}

#[test]
fn bootle_lantern_runtime_verifies_without_effects_and_enforces_the_exact_proof_cap() {
    let fixture = bootle_lantern_fixture();
    let PrivacyProofV1::IrohaBootleLanternAnoncredV1(proof) = &fixture.envelope.proof else {
        unreachable!("Bootle/Lantern fixture")
    };
    assert_eq!(proof.as_bytes().len(), BOOTLE_LANTERN_PROOF_BYTES_V1);

    let effects = verify_privacy_envelope_v1(
        &fixture.envelope,
        fixture.verification_context(&TEST_CONSENSUS_LIMITS),
    )
    .expect("valid Bootle/Lantern presentation");
    assert_eq!(
        effects.protocol_id(),
        PrivacyProtocolIdV1::IrohaBootleLanternAnoncredV1
    );
    assert_eq!(
        effects.statement_digest(),
        fixture.envelope.statement_digest
    );
    assert_eq!(effects.action_index(), 0);
    assert_eq!(effects.ledger(), &VerifiedPrivacyLedgerEffectsV1::None);

    let proof_len =
        u32::try_from(proof.as_bytes().len()).expect("Bootle/Lantern proof length fits u32");
    let mut exact_limit = TEST_CONSENSUS_LIMITS;
    exact_limit.max_proof_bytes_per_action = proof_len;
    verify_privacy_envelope_v1(
        &fixture.envelope,
        fixture.verification_context(&exact_limit),
    )
    .expect("exact proof-byte boundary is admitted");

    let mut one_byte_below = exact_limit;
    one_byte_below.max_proof_bytes_per_action = proof_len - 1;
    assert!(matches!(
        verify_privacy_envelope_v1(
            &fixture.envelope,
            fixture.verification_context(&one_byte_below)
        ),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));
}

#[test]
fn bootle_lantern_trusted_policy_is_mandatory_valid_active_and_exact() {
    let fixture = bootle_lantern_fixture();

    let mut missing = fixture.verification_context(&TEST_CONSENSUS_LIMITS);
    missing.bootle_lantern_policy = None;
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, missing),
        Err(PrivacyVerificationErrorV1::BootleLanternState(detail))
            if detail.code == PrivacyBootleLanternStateFailureCodeV1::MissingTrustedPolicy
    ));

    let mut corrupt = fixture.policy.clone();
    corrupt.record_digest.0[0] ^= 1;
    let mut corrupt_context = fixture.verification_context(&TEST_CONSENSUS_LIMITS);
    corrupt_context.bootle_lantern_policy = Some(&corrupt);
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, corrupt_context),
        Err(PrivacyVerificationErrorV1::BootleLanternState(detail))
            if detail.code == PrivacyBootleLanternStateFailureCodeV1::InvalidTrustedPolicy
    ));

    let mut revoked = fixture.policy.clone();
    revoked.epoch += 1;
    revoked.lifecycle = BootleLanternIssuerPolicyLifecycleV1::Revoked;
    redigest_bootle_lantern_policy(&mut revoked);
    revoked
        .validate_revocation_successor(&fixture.policy)
        .expect("canonical terminal successor");
    let mut revoked_context = fixture.verification_context(&TEST_CONSENSUS_LIMITS);
    revoked_context.bootle_lantern_policy = Some(&revoked);
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, revoked_context),
        Err(PrivacyVerificationErrorV1::BootleLanternState(detail))
            if detail.code == PrivacyBootleLanternStateFailureCodeV1::PolicyRevoked
    ));

    let mut rotated = fixture.policy.clone();
    rotated.epoch += 1;
    rotated.required_disclosure_bitmap |= 1;
    redigest_bootle_lantern_policy(&mut rotated);
    rotated
        .validate_rotation_successor(&fixture.policy)
        .expect("canonical active successor");
    let mut rotated_context = fixture.verification_context(&TEST_CONSENSUS_LIMITS);
    rotated_context.bootle_lantern_policy = Some(&rotated);
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, rotated_context),
        Err(PrivacyVerificationErrorV1::NativeBootleLantern(_))
    ));
}

#[test]
fn bootle_lantern_wire_rejects_truncation_extension_malleation_and_cross_suite_replay() {
    let fixture = bootle_lantern_fixture();
    let PrivacyProofV1::IrohaBootleLanternAnoncredV1(valid_proof) = &fixture.envelope.proof else {
        unreachable!("Bootle/Lantern fixture")
    };
    let proof_len = valid_proof.as_bytes().len();

    for length in [1, proof_len / 3, proof_len / 2, proof_len - 1] {
        let mut candidate = fixture.envelope.clone();
        let PrivacyProofV1::IrohaBootleLanternAnoncredV1(bytes) = &mut candidate.proof else {
            unreachable!("Bootle/Lantern fixture")
        };
        bytes.bytes.truncate(length);
        assert!(
            matches!(
                verify_privacy_envelope_v1(
                    &candidate,
                    fixture.verification_context(&TEST_CONSENSUS_LIMITS)
                ),
                Err(PrivacyVerificationErrorV1::NativeBootleLantern(_))
            ),
            "truncated Bootle/Lantern proof length {length} was not rejected by the native boundary"
        );
    }

    for suffix in [&[0_u8][..], &[0xff][..], &[0, 0xff][..]] {
        let mut candidate = fixture.envelope.clone();
        let PrivacyProofV1::IrohaBootleLanternAnoncredV1(bytes) = &mut candidate.proof else {
            unreachable!("Bootle/Lantern fixture")
        };
        bytes.bytes.extend_from_slice(suffix);
        assert!(matches!(
            verify_privacy_envelope_v1(
                &candidate,
                fixture.verification_context(&TEST_CONSENSUS_LIMITS)
            ),
            Err(PrivacyVerificationErrorV1::NativeBootleLantern(_))
        ));
    }

    for offset in [0, 1, proof_len / 3, proof_len / 2, proof_len - 1] {
        let mut candidate = fixture.envelope.clone();
        let PrivacyProofV1::IrohaBootleLanternAnoncredV1(bytes) = &mut candidate.proof else {
            unreachable!("Bootle/Lantern fixture")
        };
        bytes.bytes[offset] ^= 0x80;
        assert!(matches!(
            verify_privacy_envelope_v1(
                &candidate,
                fixture.verification_context(&TEST_CONSENSUS_LIMITS)
            ),
            Err(PrivacyVerificationErrorV1::NativeBootleLantern(_))
        ));
    }

    let mut noncanonical_residue = fixture.envelope.clone();
    let PrivacyProofV1::IrohaBootleLanternAnoncredV1(bytes) = &mut noncanonical_residue.proof
    else {
        unreachable!("Bootle/Lantern fixture")
    };
    bytes.bytes[8..16].fill(0xff);
    assert!(matches!(
        verify_privacy_envelope_v1(
            &noncanonical_residue,
            fixture.verification_context(&TEST_CONSENSUS_LIMITS)
        ),
        Err(PrivacyVerificationErrorV1::NativeBootleLantern(_))
    ));

    let mut cross_suite = fixture.envelope.clone();
    cross_suite.proof = PrivacyProofV1::IrohaJindoPolynomialCommitmentV0(PrivacyProofBytesV1::new(
        valid_proof.as_bytes().to_vec(),
    ));
    assert!(matches!(
        verify_privacy_envelope_v1(
            &cross_suite,
            fixture.verification_context(&TEST_CONSENSUS_LIMITS)
        ),
        Err(PrivacyVerificationErrorV1::Envelope(_))
    ));
}

#[test]
fn bootle_lantern_statement_intent_chain_genesis_action_and_policy_are_proof_bound() {
    let fixture = bootle_lantern_fixture();

    let statement_mutations: [fn(&mut IrohaBootleLanternAnoncredStatementV1); 8] = [
        |statement| statement.context.transaction_intent_digest.0[0] ^= 1,
        |statement| statement.issuer_id.0[0] ^= 1,
        |statement| statement.policy_id.0[0] ^= 1,
        |statement| statement.issuer_policy_epoch += 1,
        |statement| statement.issuer_policy_record_digest.0[0] ^= 1,
        |statement| statement.issuer_parameter_id.0[0] ^= 1,
        |statement| statement.issuer_parameter_digest.0[0] ^= 1,
        |statement| statement.disclosures[0].value.0[0] ^= 1,
    ];
    for mutate in statement_mutations {
        let mut candidate = fixture.envelope.clone();
        mutate(bootle_lantern_statement_mut(&mut candidate));
        refresh_statement_digest(&mut candidate);
        assert!(matches!(
            verify_privacy_envelope_v1(
                &candidate,
                fixture.verification_context(&TEST_CONSENSUS_LIMITS)
            ),
            Err(PrivacyVerificationErrorV1::NativeBootleLantern(_))
        ));
    }

    let replay_chain = ChainId::from("taira-privacy-bootle-lantern-replay");
    let mut changed_chain = fixture.envelope.clone();
    bootle_lantern_statement_mut(&mut changed_chain)
        .context
        .chain_id = replay_chain.clone();
    refresh_statement_digest(&mut changed_chain);
    let mut replay_context = fixture.verification_context(&TEST_CONSENSUS_LIMITS);
    replay_context.chain_id = &replay_chain;
    assert!(matches!(
        verify_privacy_envelope_v1(&changed_chain, replay_context),
        Err(PrivacyVerificationErrorV1::NativeBootleLantern(_))
    ));

    let mut changed_genesis = fixture.verification_context(&TEST_CONSENSUS_LIMITS);
    changed_genesis.genesis_hash[0] ^= 1;
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, changed_genesis),
        Err(PrivacyVerificationErrorV1::NativeBootleLantern(_))
    ));

    let mut changed_action = fixture.envelope.clone();
    bootle_lantern_statement_mut(&mut changed_action)
        .context
        .action_index = 1;
    refresh_statement_digest(&mut changed_action);
    let mut action_context = fixture.verification_context(&TEST_CONSENSUS_LIMITS);
    action_context.expected_action_index = 1;
    assert!(matches!(
        verify_privacy_envelope_v1(&changed_action, action_context),
        Err(PrivacyVerificationErrorV1::NativeBootleLantern(_))
            | Err(PrivacyVerificationErrorV1::Envelope(_))
    ));

    let mut altered_activation = fixture.activation;
    altered_activation.engine_manifest_digest.0[0] ^= 1;
    let mut activation_context = fixture.verification_context(&TEST_CONSENSUS_LIMITS);
    activation_context.activation = &altered_activation;
    assert!(matches!(
        verify_privacy_envelope_v1(&fixture.envelope, activation_context),
        Err(PrivacyVerificationErrorV1::CompiledActivation(_))
    ));
}

#[test]
fn every_governed_envelope_binding_fails_closed_when_tampered() {
    let (envelope, activation, chain_id) = valid_envelope();
    let mutations: [(&str, fn(&mut PrivacyProofEnvelopeV1)); 9] = [
        ("protocol", |value| {
            value.protocol_id = PrivacyProtocolIdV1::AnonymousPgcKOutOfNV1
        }),
        ("parameter-id", |value| value.parameter_id.0[0] ^= 1),
        ("parameter-digest", |value| value.parameter_digest.0[0] ^= 1),
        ("verifier-digest", |value| value.verifier_digest.0[0] ^= 1),
        ("schema-digest", |value| {
            value.statement_schema_digest.0[0] ^= 1
        }),
        ("engine-manifest", |value| {
            value.engine_manifest_digest.0[0] ^= 1
        }),
        ("statement-digest", |value| value.statement_digest.0[0] ^= 1),
        ("proof-system", |value| {
            value.proof_system_id = PrivacyProofSystemIdV1::StarkFriSha256Goldilocks
        }),
        ("engine", |value| {
            value.engine_id = PrivacyEngineIdV1::NativeGoldilocksStarkFri
        }),
    ];
    for (label, mutate) in mutations {
        let mut candidate = envelope.clone();
        mutate(&mut candidate);
        assert_rejected(&candidate, &activation, &chain_id, label);
    }
}

#[test]
fn every_statement_context_artifact_binding_fails_closed_when_tampered() {
    let (envelope, activation, chain_id) = valid_envelope();
    let mutations: [(&str, fn(&mut PrivacyStatementContextV1)); 5] = [
        ("statement-parameter-id", |context| {
            context.parameter_id.0[0] ^= 1
        }),
        ("statement-parameter-digest", |context| {
            context.parameter_digest.0[0] ^= 1
        }),
        ("statement-verifier-digest", |context| {
            context.verifier_digest.0[0] ^= 1
        }),
        ("statement-schema-digest", |context| {
            context.statement_schema_digest.0[0] ^= 1
        }),
        ("statement-engine-manifest", |context| {
            context.engine_manifest_digest.0[0] ^= 1
        }),
    ];
    for (label, mutate) in mutations {
        let mut candidate = envelope.clone();
        mutate(&mut verange_statement_mut(&mut candidate).context);
        refresh_statement_digest(&mut candidate);
        assert_rejected(&candidate, &activation, &chain_id, label);
    }
}
