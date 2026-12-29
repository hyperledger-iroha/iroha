#[test]
fn retail_transfer_to_treasury_requires_separate_signed_fee() {
    let user = account(1);
    let treasury = account(2);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let tx = tx(
        1,
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &treasury),
            transfer(&user, &fee_asset, minor_units(10), &treasury),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );

    enforce_policy(&tx, &policy)
        .expect("treasury-destination principal requires a separate signed fee instruction");
}

#[test]
fn single_treasury_transfer_cannot_be_signed_as_standalone_fee() {
    let user = account(1);
    let treasury = account(2);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let tx = tx(
        1,
        vec![transfer(&user, &fee_asset, minor_units(10), &treasury)],
        metadata_for_fee_instruction(&policy, 0),
    );

    assert_eq!(
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeAmount {
            expected_minor_units: 0,
            observed_minor_units: 10,
        })
    );
}

#[test]
fn treasury_payout_requires_enacted_payout_lifecycle() {
    let user = account(1);
    let treasury = account(2);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);

    let treasury_payout = tx(
        2,
        vec![transfer(
            &treasury,
            &fee_asset,
            Quantity::from(1_u64),
            &user,
        )],
        Metadata::default(),
    );
    assert_eq!(
        enforce_policy(&treasury_payout, &policy),
        Err(ValidationFeeAdmissionError::MissingFee {
            required_minor_units: TEST_VALIDATION_FEE_MINOR_UNITS
        })
    );
}

#[test]
fn non_exempt_treasury_payout_is_accepted_with_exact_fee() {
    let user = account(1);
    let treasury = account(2);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);

    let treasury_payout = tx(
        2,
        vec![
            transfer(&treasury, &fee_asset, Quantity::from(1_u64), &user),
            transfer(&treasury, &fee_asset, minor_units(10), &treasury),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );
    enforce_policy(&treasury_payout, &policy)
        .expect("non-exempt treasury payout can pay the exact protocol fee");
}

#[test]
fn ordinary_sbd_transfer_from_bound_treasury_remains_fee_bearing() {
    let user = account(1);
    let binding = treasury_payout_binding(test_contract_address(), b"bound-pool");
    let treasury = binding.treasury_account_id.clone();
    let policy = policy_with_treasury_payout_lifecycle(binding);
    let fee_asset = policy_fee_asset(&policy);

    let treasury_payout = tx(
        2,
        vec![transfer(
            &treasury,
            &fee_asset,
            Quantity::from(1_u64),
            &user,
        )],
        Metadata::default(),
    );
    assert_eq!(
        enforce_policy(&treasury_payout, &policy),
        Err(ValidationFeeAdmissionError::MissingFee {
            required_minor_units: TEST_VALIDATION_FEE_MINOR_UNITS,
        }),
        "the exemption is available only to the exact bound opaque runtime plan",
    );
}

#[test]
fn sub_minor_fee_amount_is_rejected() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let tx = tx(
        1,
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(
                &user,
                &fee_asset,
                "0.00001".parse().expect("canonical quantity"),
                &treasury,
            ),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );

    assert_eq!(
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::NonMinorUnitAmount {
            instruction_index: 1,
            scale: 5,
            policy_scale: TEST_VALIDATION_FEE_ASSET_SCALE
        })
    );
}

#[test]
fn policy_version_metadata_is_required_and_exact() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let instructions = || {
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(&user, &fee_asset, minor_units(10), &treasury),
        ]
    };

    let missing_metadata_tx = tx(
        1,
        instructions(),
        metadata_for_fee_instruction_coordinate(1),
    );
    assert_eq!(
        enforce_policy(&missing_metadata_tx, &policy),
        Err(ValidationFeeAdmissionError::MissingPolicyVersionMetadata)
    );

    let mut wrong_version = metadata_for_fee_instruction(&policy, 1);
    wrong_version.insert(
        Name::from_str(VALIDATION_FEE_POLICY_VERSION_METADATA_KEY).expect("metadata key"),
        Json::new(policy.policy_version + 1),
    );
    let wrong_version_tx = tx(1, instructions(), wrong_version);
    assert_eq!(
        enforce_policy(&wrong_version_tx, &policy),
        Err(ValidationFeeAdmissionError::WrongPolicyVersionMetadata {
            expected_version: 1,
            observed_version: 2
        })
    );
}

#[test]
fn wrong_policy_hash_metadata_is_rejected() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let mut metadata = metadata_for_fee_instruction(&policy, 1);
    metadata.insert(
        Name::from_str(VALIDATION_FEE_POLICY_HASH_METADATA_KEY).expect("metadata key"),
        Json::new(hex::encode([9u8; 32])),
    );
    let tx = tx(
        1,
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(&user, &fee_asset, minor_units(10), &treasury),
        ],
        metadata,
    );

    assert!(matches!(
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::WrongPolicyHashMetadata { .. })
    ));
}

#[test]
fn zero_qualifying_transaction_rejects_mismatched_validation_fee_policy_metadata() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let non_fee_asset = asset_definition("xor");
    let mut metadata = metadata_for(&policy);
    let observed_hash_hex = hex::encode([9u8; 32]);
    metadata.insert(
        Name::from_str(VALIDATION_FEE_POLICY_HASH_METADATA_KEY).expect("metadata key"),
        Json::new(observed_hash_hex.clone()),
    );
    let tx = tx(
        1,
        vec![transfer(
            &user,
            &non_fee_asset,
            Quantity::from(1_u64),
            &recipient,
        )],
        metadata,
    );

    assert_eq!(
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::WrongPolicyHashMetadata {
            expected_hash_hex: hex::encode(policy.policy_hash().expect("policy hash")),
            observed_hash_hex,
        })
    );
}

#[test]
fn zero_qualifying_transaction_with_fee_coordinate_requires_policy_metadata() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let non_fee_asset = asset_definition("xor");
    let tx = tx(
        1,
        vec![transfer(
            &user,
            &non_fee_asset,
            Quantity::from(1_u64),
            &recipient,
        )],
        metadata_for_fee_instruction_coordinate(0),
    );

    assert_eq!(
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::MissingPolicyVersionMetadata)
    );
}

#[test]
fn zero_qualifying_transaction_rejects_dangling_fee_entry_coordinate() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let non_fee_asset = asset_definition("xor");
    let mut metadata = metadata_for(&policy);
    metadata.insert(
        Name::from_str(VALIDATION_FEE_TRANSFER_ENTRY_INDEX_METADATA_KEY).expect("metadata key"),
        Json::new(0u64),
    );
    let tx = tx(
        1,
        vec![transfer(
            &user,
            &non_fee_asset,
            Quantity::from(1_u64),
            &recipient,
        )],
        metadata,
    );

    assert_eq!(
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::MalformedFeeInstructionMetadata)
    );
}

#[test]
fn batch_entries_are_charged_per_entry() {
    let user = account(1);
    let recipient_a = account(2);
    let recipient_b = account(3);
    let treasury = account(4);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let tx = tx(
        1,
        vec![
            TransferAssetBatch::new(vec![
                TransferAssetBatchEntry::new(user.clone(), recipient_a, fee_asset.clone(), 1_u64),
                TransferAssetBatchEntry::new(user.clone(), recipient_b, fee_asset.clone(), 1_u64),
                TransferAssetBatchEntry::new(user, treasury, fee_asset, minor_units(20)),
            ])
            .into(),
        ],
        metadata_for_fee_batch_entry(&policy, 0, 2),
    );

    assert_eq!(
        enforce_policy_with_credit(&tx, &policy).expect("batch aggregate fee validates"),
        20,
        "a signed batch credits exactly its aggregate protocol fee"
    );
}

#[test]
fn batch_entries_reject_underpayment_and_overpayment() {
    let user = account(1);
    let recipient_a = account(2);
    let recipient_b = account(3);
    let treasury = account(4);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);

    for (observed, expected_error) in [
        (
            10,
            ValidationFeeAdmissionError::WrongFeeAmount {
                expected_minor_units: 20,
                observed_minor_units: 10,
            },
        ),
        (
            30,
            ValidationFeeAdmissionError::WrongFeeAmount {
                expected_minor_units: 20,
                observed_minor_units: 30,
            },
        ),
    ] {
        let tx = tx(
            1,
            vec![
                TransferAssetBatch::new(vec![
                    TransferAssetBatchEntry::new(
                        user.clone(),
                        recipient_a.clone(),
                        fee_asset.clone(),
                        1_u64,
                    ),
                    TransferAssetBatchEntry::new(
                        user.clone(),
                        recipient_b.clone(),
                        fee_asset.clone(),
                        1_u64,
                    ),
                    TransferAssetBatchEntry::new(
                        user.clone(),
                        treasury.clone(),
                        fee_asset.clone(),
                        minor_units(observed),
                    ),
                ])
                .into(),
            ],
            metadata_for_fee_batch_entry(&policy, 0, 2),
        );

        assert_eq!(enforce_policy(&tx, &policy), Err(expected_error));
    }
}

#[test]
fn batch_fee_coordinate_pointing_at_principal_entry_is_rejected() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let tx = tx(
        1,
        vec![
            TransferAssetBatch::new(vec![
                TransferAssetBatchEntry::new(
                    user.clone(),
                    recipient.clone(),
                    fee_asset.clone(),
                    1_u64,
                ),
                TransferAssetBatchEntry::new(user, treasury.clone(), fee_asset, minor_units(10)),
            ])
            .into(),
        ],
        metadata_for_fee_batch_entry(&policy, 0, 0),
    );

    assert_eq!(
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeBeneficiary {
            instruction_index: 0,
            entry_index: Some(0),
            expected_account_id: treasury.to_string(),
            observed_account_id: recipient.to_string(),
        })
    );
}

#[test]
fn batch_fee_entry_rejects_wrong_treasury_asset_and_source() {
    let user = account(1);
    let recipient_a = account(2);
    let recipient_b = account(3);
    let treasury = account(4);
    let wrong_treasury = account(5);
    let sponsor = account(6);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let xor = asset_definition("xor");

    let wrong_treasury_tx = tx(
        1,
        vec![
            TransferAssetBatch::new(vec![
                TransferAssetBatchEntry::new(
                    user.clone(),
                    recipient_a.clone(),
                    fee_asset.clone(),
                    1_u64,
                ),
                TransferAssetBatchEntry::new(
                    user.clone(),
                    recipient_b.clone(),
                    fee_asset.clone(),
                    1_u64,
                ),
                TransferAssetBatchEntry::new(
                    user.clone(),
                    wrong_treasury.clone(),
                    fee_asset.clone(),
                    minor_units(20),
                ),
            ])
            .into(),
        ],
        metadata_for_fee_batch_entry(&policy, 0, 2),
    );
    assert_eq!(
        enforce_policy(&wrong_treasury_tx, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeBeneficiary {
            instruction_index: 0,
            entry_index: Some(2),
            expected_account_id: treasury.to_string(),
            observed_account_id: wrong_treasury.to_string(),
        })
    );

    let wrong_asset_tx = tx(
        1,
        vec![
            TransferAssetBatch::new(vec![
                TransferAssetBatchEntry::new(
                    user.clone(),
                    recipient_a.clone(),
                    fee_asset.clone(),
                    1_u64,
                ),
                TransferAssetBatchEntry::new(
                    user.clone(),
                    recipient_b.clone(),
                    fee_asset.clone(),
                    1_u64,
                ),
                TransferAssetBatchEntry::new(user.clone(), treasury.clone(), xor, minor_units(20)),
            ])
            .into(),
        ],
        metadata_for_fee_batch_entry(&policy, 0, 2),
    );
    assert_eq!(
        enforce_policy(&wrong_asset_tx, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeAsset {
            instruction_index: 0,
            entry_index: Some(2),
        })
    );

    let wrong_source_tx = tx(
        1,
        vec![
            TransferAssetBatch::new(vec![
                TransferAssetBatchEntry::new(user.clone(), recipient_a, fee_asset.clone(), 1_u64),
                TransferAssetBatchEntry::new(user, recipient_b, fee_asset.clone(), 1_u64),
                TransferAssetBatchEntry::new(sponsor, treasury.clone(), fee_asset, minor_units(20)),
            ])
            .into(),
        ],
        metadata_for_fee_batch_entry(&policy, 0, 2),
    );
    assert_eq!(
        enforce_policy(&wrong_source_tx, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeSource {
            instruction_index: 0,
            entry_index: Some(2),
        })
    );
}

#[test]
fn multisig_proposal_fee_asset_transfer_requires_context_fee() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let multisig = account(4);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let proposal = MultisigPropose::new(
        multisig.clone(),
        vec![transfer(
            &multisig,
            &fee_asset,
            Quantity::from(1_u64),
            &recipient,
        )],
        None,
    );
    let missing_fee_tx = tx(1, vec![proposal.into()], metadata_for(&policy));

    assert_eq!(
        enforce_policy(&missing_fee_tx, &policy),
        Err(ValidationFeeAdmissionError::MissingMultisigFeeMarker { context_index: 1 })
    );

    let top_level_fee = tx(
        1,
        vec![
            MultisigPropose::new(
                multisig.clone(),
                with_multisig_fee_marker(
                    &policy,
                    vec![
                        transfer(&multisig, &fee_asset, Quantity::from(1_u64), &recipient),
                        transfer(&multisig, &fee_asset, minor_units(10), &treasury),
                    ],
                    1,
                    None,
                ),
                None,
            )
            .into(),
            Log::new(Level::INFO, "outer index spacer".to_owned()).into(),
            transfer(&user, &fee_asset, minor_units(10), &treasury),
        ],
        metadata_for_fee_instruction(&policy, 2),
    );
    assert_eq!(
        enforce_policy(&top_level_fee, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeAmount {
            expected_minor_units: 0,
            observed_minor_units: 10
        })
    );
}

#[test]
fn multisig_proposal_context_fee_validates() {
    let recipient = account(2);
    let treasury = account(3);
    let multisig = account(4);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let tx = tx(
        1,
        vec![
            MultisigPropose::new(
                multisig.clone(),
                with_multisig_fee_marker(
                    &policy,
                    vec![
                        transfer(&multisig, &fee_asset, Quantity::from(1_u64), &recipient),
                        transfer(&multisig, &fee_asset, minor_units(10), &treasury),
                    ],
                    1,
                    None,
                ),
                None,
            )
            .into(),
        ],
        metadata_for(&policy),
    );

    enforce_policy(&tx, &policy).expect("multisig proposal context fee validates");
}

#[test]
fn multisig_fee_credits_only_when_deferred_instructions_execute() {
    let recipient = account(2);
    let treasury = account(3);
    let multisig = account(4);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let deferred_instructions = with_multisig_fee_marker(
        &policy,
        vec![
            transfer(&multisig, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(
                &multisig,
                &fee_asset,
                minor_units(TEST_VALIDATION_FEE_MINOR_UNITS),
                &treasury,
            ),
        ],
        1,
        None,
    );
    let proposal_transaction = tx(
        1,
        vec![MultisigPropose::new(multisig.clone(), deferred_instructions.clone(), None).into()],
        metadata_for(&policy),
    );

    assert_eq!(
        enforce_policy_with_credit(&proposal_transaction, &policy)
            .expect("signed proposal must validate"),
        0,
        "registering a proposal cannot credit DS that has not moved"
    );
    assert_eq!(
        enforce_deferred_policy_with_credit(&multisig, &deferred_instructions, &policy)
            .expect("executing the stored multisig instructions must validate"),
        TEST_VALIDATION_FEE_MINOR_UNITS,
        "the exact marker-bound fee credits when the proposal actually executes"
    );
}

#[test]
fn multisig_proposal_signed_fee_coordinate_resolves_unique_nested_context() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let multisig = account(4);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let nested_proposal = || {
        MultisigPropose::new(
            multisig.clone(),
            with_multisig_fee_marker(
                &policy,
                vec![
                    transfer(&multisig, &fee_asset, Quantity::from(1_u64), &recipient),
                    transfer(&multisig, &fee_asset, minor_units(10), &treasury),
                ],
                1,
                None,
            ),
            None,
        )
    };

    let exact = tx(
        1,
        vec![nested_proposal().into()],
        metadata_for_fee_instruction(&policy, 1),
    );
    enforce_policy(&exact, &policy)
        .expect("signed fee coordinate should resolve the unique nested proposal context");

    let wrong = tx(
        1,
        vec![nested_proposal().into()],
        metadata_for_fee_instruction(&policy, 0),
    );
    assert_eq!(
        enforce_policy(&wrong, &policy),
        Err(ValidationFeeAdmissionError::ConflictingMultisigFeeCoordinate { context_index: 1 })
    );

    let ambiguous = tx(
        1,
        vec![
            nested_proposal().into(),
            transfer(
                &user,
                &asset_definition("xor"),
                Quantity::from(1_u64),
                &recipient,
            ),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );
    assert_eq!(
        enforce_policy(&ambiguous, &policy),
        Err(
            ValidationFeeAdmissionError::AmbiguousFeeInstructionCoordinate {
                instruction_index: 1,
                entry_index: None,
            }
        )
    );
}

#[test]
fn nested_fee_coordinate_does_not_implicitly_designate_top_level_treasury_inflow() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let multisig = account(4);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let nested_proposal = MultisigPropose::new(
        multisig.clone(),
        with_multisig_fee_marker(
            &policy,
            vec![
                transfer(&multisig, &fee_asset, Quantity::from(1_u64), &recipient),
                transfer(&multisig, &fee_asset, minor_units(10), &treasury),
            ],
            1,
            None,
        ),
        None,
    );
    let tx = tx(
        1,
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            nested_proposal.into(),
            transfer(&user, &fee_asset, minor_units(10), &treasury),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );

    assert_eq!(
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::MissingFeeInstructionCoordinate)
    );
}

#[test]
fn multisig_proposal_context_fee_requires_policy_coordinates() {
    let recipient = account(2);
    let treasury = account(3);
    let multisig = account(4);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let tx = tx(
        1,
        vec![
            MultisigPropose::new(
                multisig.clone(),
                with_multisig_fee_marker(
                    &policy,
                    vec![
                        transfer(&multisig, &fee_asset, Quantity::from(1_u64), &recipient),
                        transfer(&multisig, &fee_asset, minor_units(10), &treasury),
                    ],
                    1,
                    None,
                ),
                None,
            )
            .into(),
        ],
        Metadata::default(),
    );

    assert_eq!(
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::MissingPolicyVersionMetadata)
    );
}

#[test]
fn multisig_proposal_context_fee_rejects_wrong_amounts() {
    let recipient = account(2);
    let treasury = account(3);
    let multisig = account(4);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);

    for (observed, expected_error) in [
        (
            9,
            ValidationFeeAdmissionError::WrongFeeAmount {
                expected_minor_units: 10,
                observed_minor_units: 9,
            },
        ),
        (
            11,
            ValidationFeeAdmissionError::WrongFeeAmount {
                expected_minor_units: 10,
                observed_minor_units: 11,
            },
        ),
    ] {
        let tx = tx(
            1,
            vec![
                MultisigPropose::new(
                    multisig.clone(),
                    with_multisig_fee_marker(
                        &policy,
                        vec![
                            transfer(&multisig, &fee_asset, Quantity::from(1_u64), &recipient),
                            transfer(&multisig, &fee_asset, minor_units(observed), &treasury),
                        ],
                        1,
                        None,
                    ),
                    None,
                )
                .into(),
            ],
            metadata_for(&policy),
        );

        assert_eq!(enforce_policy(&tx, &policy), Err(expected_error));
    }
}

#[test]
fn multisig_proposal_context_fee_rejects_wrong_treasury_asset_and_source() {
    let recipient = account(2);
    let treasury = account(3);
    let multisig = account(4);
    let wrong_treasury = account(5);
    let sponsor = account(6);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let xor = asset_definition("xor");

    let wrong_treasury_tx = tx(
        1,
        vec![
            MultisigPropose::new(
                multisig.clone(),
                with_multisig_fee_marker(
                    &policy,
                    vec![
                        transfer(&multisig, &fee_asset, Quantity::from(1_u64), &recipient),
                        transfer(&multisig, &fee_asset, minor_units(10), &wrong_treasury),
                    ],
                    1,
                    None,
                ),
                None,
            )
            .into(),
        ],
        metadata_for(&policy),
    );
    assert_eq!(
        enforce_policy(&wrong_treasury_tx, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeBeneficiary {
            instruction_index: 1,
            entry_index: None,
            expected_account_id: treasury.to_string(),
            observed_account_id: wrong_treasury.to_string(),
        })
    );

    let wrong_asset_tx = tx(
        1,
        vec![
            MultisigPropose::new(
                multisig.clone(),
                with_multisig_fee_marker(
                    &policy,
                    vec![
                        transfer(&multisig, &fee_asset, Quantity::from(1_u64), &recipient),
                        transfer(&multisig, &xor, minor_units(10), &treasury),
                    ],
                    1,
                    None,
                ),
                None,
            )
            .into(),
        ],
        metadata_for(&policy),
    );
    assert_eq!(
        enforce_policy(&wrong_asset_tx, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeAsset {
            instruction_index: 1,
            entry_index: None,
        })
    );

    let wrong_source_tx = tx(
        1,
        vec![
            MultisigPropose::new(
                multisig.clone(),
                with_multisig_fee_marker(
                    &policy,
                    vec![
                        transfer(&multisig, &fee_asset, Quantity::from(1_u64), &recipient),
                        transfer(&sponsor, &fee_asset, minor_units(10), &treasury),
                    ],
                    1,
                    None,
                ),
                None,
            )
            .into(),
        ],
        metadata_for(&policy),
    );
    assert_eq!(
        enforce_policy(&wrong_source_tx, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeSource {
            instruction_index: 1,
            entry_index: None,
        })
    );
}

#[test]
fn multisig_proposal_batch_entries_are_charged_per_entry() {
    let recipient_a = account(2);
    let recipient_b = account(3);
    let treasury = account(4);
    let multisig = account(5);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let proposal = MultisigPropose::new(
        multisig.clone(),
        with_multisig_fee_marker(
            &policy,
            vec![
                TransferAssetBatch::new(vec![
                    TransferAssetBatchEntry::new(
                        multisig.clone(),
                        recipient_a,
                        fee_asset.clone(),
                        1_u64,
                    ),
                    TransferAssetBatchEntry::new(
                        multisig.clone(),
                        recipient_b,
                        fee_asset.clone(),
                        1_u64,
                    ),
                    TransferAssetBatchEntry::new(multisig, treasury, fee_asset, minor_units(20)),
                ])
                .into(),
            ],
            0,
            Some(2),
        ),
        None,
    );
    let tx = tx(1, vec![proposal.into()], metadata_for(&policy));

    enforce_policy(&tx, &policy).expect("multisig batch aggregate fee validates");
}

#[test]
fn multisig_proposal_batch_entries_reject_underpayment_and_overpayment() {
    let recipient_a = account(2);
    let recipient_b = account(3);
    let treasury = account(4);
    let multisig = account(5);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);

    for (observed, expected_error) in [
        (
            19,
            ValidationFeeAdmissionError::WrongFeeAmount {
                expected_minor_units: 20,
                observed_minor_units: 19,
            },
        ),
        (
            21,
            ValidationFeeAdmissionError::WrongFeeAmount {
                expected_minor_units: 20,
                observed_minor_units: 21,
            },
        ),
    ] {
        let proposal = MultisigPropose::new(
            multisig.clone(),
            with_multisig_fee_marker(
                &policy,
                vec![
                    TransferAssetBatch::new(vec![
                        TransferAssetBatchEntry::new(
                            multisig.clone(),
                            recipient_a.clone(),
                            fee_asset.clone(),
                            1_u64,
                        ),
                        TransferAssetBatchEntry::new(
                            multisig.clone(),
                            recipient_b.clone(),
                            fee_asset.clone(),
                            1_u64,
                        ),
                        TransferAssetBatchEntry::new(
                            multisig.clone(),
                            treasury.clone(),
                            fee_asset.clone(),
                            minor_units(observed),
                        ),
                    ])
                    .into(),
                ],
                0,
                Some(2),
            ),
            None,
        );
        let tx = tx(1, vec![proposal.into()], metadata_for(&policy));

        assert_eq!(enforce_policy(&tx, &policy), Err(expected_error));
    }
}
