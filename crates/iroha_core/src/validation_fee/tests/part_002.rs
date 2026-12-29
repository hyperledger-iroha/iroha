#[test]
fn newly_dispatchable_native_instruction_fails_until_explicitly_classified() {
    let treasury = account(3);
    let policy = policy(&treasury);
    let instruction: InstructionBox = iroha_data_model::isi::InvalidInstruction::new(
        "future.native.instruction",
        [0xAB; 32],
        "classification coverage sentinel",
    )
    .into();
    let type_name = core::any::type_name::<iroha_data_model::isi::InvalidInstruction>();

    assert_eq!(
        crate::smartcontracts::isi::registered_native_instruction_type_name(&instruction),
        Some(type_name),
        "coverage sentinel must be on the real native dispatch surface"
    );
    assert_eq!(
        native_instruction_ds_effect_disposition(&instruction, &policy_fee_asset(&policy)),
        NativeInstructionDsEffectDisposition::UnclassifiedDispatchable(type_name)
    );
    assert_eq!(
        enforce_policy(&tx(1, vec![instruction], Metadata::default()), &policy),
        Err(ValidationFeeAdmissionError::UnclassifiedNativeInstruction {
            context_index: 0,
            instruction_index: 0,
            registered_type_name: Some(type_name),
        })
    );
}

#[test]
fn custom_instruction_without_effect_disposition_fails_closed() {
    let treasury = account(3);
    let policy = policy(&treasury);
    let instruction: InstructionBox =
        CustomInstruction::new(Json::new("unclassified custom effect")).into();

    assert_eq!(
        native_instruction_ds_effect_disposition(&instruction, &policy_fee_asset(&policy)),
        NativeInstructionDsEffectDisposition::Unknown
    );
    assert_eq!(
        enforce_policy(&tx(1, vec![instruction], Metadata::default()), &policy),
        Err(ValidationFeeAdmissionError::UnclassifiedNativeInstruction {
            context_index: 0,
            instruction_index: 0,
            registered_type_name: None,
        })
    );
}

#[test]
fn active_policy_allows_balance_neutral_permissionless_contract_deployment_steps() {
    use iroha_data_model::{
        isi::smart_contract_code::{
            ActivateContractInstance, CancelSmartContractCodeUpload, CommitContractDeployment,
            FinalizeSmartContractCodeUpload, RegisterSmartContractBytes, RegisterSmartContractCode,
            UploadSmartContractCodeChunk,
        },
        smart_contract::manifest::ContractManifest,
    };

    let treasury = account(3);
    let policy = policy(&treasury);
    let code_hash = Hash::new(b"permissionless-contract-artifact");
    let contract_address: iroha_data_model::smart_contract::ContractAddress =
        "tairac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjqddcyq8"
            .parse()
            .expect("contract address");
    let instructions: Vec<InstructionBox> = vec![
        RegisterSmartContractBytes {
            code_hash,
            code: Vec::new(),
        }
        .into(),
        UploadSmartContractCodeChunk {
            code_hash,
            total_size: 1,
            chunk_index: 0,
            chunk_count: 1,
            chunk: vec![0],
        }
        .into(),
        FinalizeSmartContractCodeUpload {
            code_hash,
            total_size: 1,
            chunk_count: 1,
        }
        .into(),
        CancelSmartContractCodeUpload { code_hash }.into(),
        RegisterSmartContractCode {
            manifest: ContractManifest {
                seiyaku_name: None,
                code_hash: Some(code_hash),
                abi_hash: None,
                compiler_fingerprint: None,
                features_bitmap: None,
                access_set_hints: None,
                entrypoints: None,
                states: None,
                kotoba: None,
                error_codes: None,
                provenance: None,
            },
        }
        .into(),
        ActivateContractInstance {
            contract_address: contract_address.clone(),
            code_hash,
        }
        .into(),
        CommitContractDeployment {
            expected_deploy_nonce: 0,
            contract_address,
            code_hash,
            contract_alias: "payments::universal".parse().expect("contract alias"),
            lease_expiry_ms: None,
            expected_previous_contract_address: None,
        }
        .into(),
    ];

    for instruction in &instructions {
        assert_eq!(
            native_instruction_ds_effect_disposition(instruction, &policy_fee_asset(&policy),),
            NativeInstructionDsEffectDisposition::AuditedNoDsEffect,
        );
    }
    assert_eq!(
        enforce_policy(&tx(1, instructions, Metadata::default()), &policy),
        Ok(()),
    );
}

#[test]
fn active_policy_rejects_contract_rebinding_and_artifact_removal_steps() {
    use iroha_data_model::isi::smart_contract_code::{
        CommitContractDeployment, DeactivateContractInstance, RemoveSmartContractBytes,
    };

    let treasury = account(3);
    let policy = policy(&treasury);
    let code_hash = Hash::new(b"immutable-contract-artifact");
    let contract_address: iroha_data_model::smart_contract::ContractAddress =
        "tairac1qyqqqqqqqqqqqqputuv64zhf0a0a4hhlqdj2lhnwuzq4xjqddcyq8"
            .parse()
            .expect("contract address");
    let instructions: Vec<InstructionBox> = vec![
        DeactivateContractInstance {
            contract_address: contract_address.clone(),
            reason: Some("attempted policy-era rebind".to_owned()),
        }
        .into(),
        RemoveSmartContractBytes {
            code_hash,
            reason: Some("attempted policy-era removal".to_owned()),
        }
        .into(),
        CommitContractDeployment {
            expected_deploy_nonce: 1,
            contract_address: contract_address.clone(),
            code_hash,
            contract_alias: "payments::universal".parse().expect("contract alias"),
            lease_expiry_ms: None,
            expected_previous_contract_address: Some(contract_address),
        }
        .into(),
    ];

    for (index, instruction) in instructions.into_iter().enumerate() {
        let instruction_wire_id = match index {
            0 => core::any::type_name::<DeactivateContractInstance>(),
            1 => core::any::type_name::<RemoveSmartContractBytes>(),
            _ => core::any::type_name::<CommitContractDeployment>(),
        };
        assert_eq!(
            enforce_policy(&tx(1, vec![instruction], Metadata::default()), &policy,),
            Err(
                ValidationFeeAdmissionError::UnsupportedNativeFeeAssetMovement {
                    context_index: 0,
                    instruction_index: 0,
                    instruction_wire_id,
                },
            ),
        );
    }
}

#[test]
fn numeric_supply_changes_are_disabled_while_policy_is_active() {
    let user = account(1);
    let treasury = account(3);
    let policy = policy(&treasury);
    let mint: InstructionBox =
        Mint::asset_quantity(1_u64, AssetId::new(policy_fee_asset(&policy), user)).into();
    let instruction_wire_id = core::any::type_name::<MintBox>();

    assert_eq!(
        enforce_policy(&tx(1, vec![mint], Metadata::default()), &policy),
        Err(
            ValidationFeeAdmissionError::UnsupportedNativeFeeAssetMovement {
                context_index: 0,
                instruction_index: 0,
                instruction_wire_id,
            }
        )
    );
}

#[test]
fn policy_ds_transfer_controls_cannot_encumber_balances() {
    let treasury = account(3);
    let policy = policy(&treasury);
    let availability: InstructionBox = iroha_data_model::isi::SetAssetTransferAvailability::new(
        treasury,
        policy_fee_asset(&policy),
        0,
        iroha_data_model::asset::AssetTransferAvailability::Disabled,
        iroha_data_model::asset::AssetTransferAvailability::Disabled,
        Some("encumber policy DS".to_owned()),
    )
    .into();
    let instruction_wire_id =
        core::any::type_name::<iroha_data_model::isi::SetAssetTransferAvailability>();

    assert_eq!(
        enforce_policy(&tx(1, vec![availability], Metadata::default()), &policy),
        Err(
            ValidationFeeAdmissionError::UnsupportedNativeFeeAssetMovement {
                context_index: 0,
                instruction_index: 0,
                instruction_wire_id,
            }
        )
    );
}

#[test]
fn audited_no_ds_effect_instruction_remains_available() {
    let treasury = account(3);
    let policy = policy(&treasury);
    let log: InstructionBox = Log::new(Level::INFO, "audit-only".to_owned()).into();

    enforce_policy(&tx(1, vec![log], Metadata::default()), &policy)
        .expect("audited no-DS-effect instruction should remain available");
}

#[test]
fn active_policy_admits_publicly_bound_kagemusha_fee_asset_conversions() {
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let top_up: InstructionBox =
        TopUpKagemushaRecursiveV4::new(kagemusha_top_up_request(&fee_asset)).into();
    let redeem: InstructionBox =
        RedeemKagemushaRecursiveV4::new(kagemusha_redeem_request(&fee_asset)).into();

    for instruction in [top_up, redeem] {
        assert_eq!(
            native_instruction_ds_effect_disposition(&instruction, &fee_asset),
            NativeInstructionDsEffectDisposition::AuditedKagemushaOfflineConversion,
        );
        let collection = collect_asset_transfers(
            &Executable::Instructions(vec![instruction.clone()].into()),
            &account(1),
            &fee_asset,
        )
        .expect("a publicly bound Kagemusha conversion must be classifiable");
        assert!(
            collection.transfers.is_empty(),
            "closed transparent/escrow conversion is not an account-to-account Transfer ISI",
        );
        enforce_policy(&tx(1, vec![instruction], Metadata::default()), &policy)
            .expect("Kagemusha conversion must remain usable for the policy fee asset");
    }
}

#[test]
fn kagemusha_conversion_admission_rejects_redirected_public_bindings() {
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);

    let mut top_up = kagemusha_top_up_request(&fee_asset);
    top_up.authorization.authority = account(2);
    assert_eq!(
        enforce_policy(
            &tx(
                1,
                vec![TopUpKagemushaRecursiveV4::new(top_up).into()],
                Metadata::default(),
            ),
            &policy,
        ),
        Err(
            ValidationFeeAdmissionError::InvalidKagemushaOfflineConversion {
                context_index: 0,
                instruction_index: 0,
                instruction_wire_id: core::any::type_name::<TopUpKagemushaRecursiveV4>(),
            },
        ),
    );

    let mut redeem = kagemusha_redeem_request(&fee_asset);
    redeem.recipient = account(2);
    assert_eq!(
        enforce_policy(
            &tx(
                1,
                vec![RedeemKagemushaRecursiveV4::new(redeem).into()],
                Metadata::default(),
            ),
            &policy,
        ),
        Err(
            ValidationFeeAdmissionError::InvalidKagemushaOfflineConversion {
                context_index: 0,
                instruction_index: 0,
                instruction_wire_id: core::any::type_name::<RedeemKagemushaRecursiveV4>(),
            },
        ),
    );
}

#[test]
fn kagemusha_conversion_does_not_exempt_adjacent_fee_asset_transfers() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let top_up: InstructionBox =
        TopUpKagemushaRecursiveV4::new(kagemusha_top_up_request(&fee_asset)).into();
    let redeem: InstructionBox =
        RedeemKagemushaRecursiveV4::new(kagemusha_redeem_request(&fee_asset)).into();
    let principal = transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient);

    for conversion in [top_up, redeem] {
        assert_eq!(
            enforce_policy(
                &tx(
                    1,
                    vec![conversion.clone(), principal.clone()],
                    Metadata::default(),
                ),
                &policy,
            ),
            Err(ValidationFeeAdmissionError::MissingFee {
                required_minor_units: TEST_VALIDATION_FEE_MINOR_UNITS,
            }),
            "an adjacent ordinary SBD transfer must still pay the exact validation fee",
        );

        let fee = transfer(
            &user,
            &fee_asset,
            minor_units(TEST_VALIDATION_FEE_MINOR_UNITS),
            &treasury,
        );
        enforce_policy(
            &tx(
                1,
                vec![conversion, principal.clone(), fee],
                metadata_for_fee_instruction(&policy, 2),
            ),
            &policy,
        )
        .expect("the ordinary transfer remains admissible with its exact signed fee");
    }
}

#[test]
fn transfer_to_unregistered_account_is_rejected_as_hidden_fee_candidate() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let collection = collect_asset_transfers(
        &Executable::Instructions(
            vec![transfer(
                &user,
                &fee_asset,
                Quantity::from(1_u64),
                &recipient,
            )]
            .into(),
        ),
        &user,
        &fee_asset,
    )
    .expect("transparent transfer is classifiable");

    assert_eq!(
        reject_potential_implicit_account_admission_fee_with(&collection, |_| false),
        Err(
            ValidationFeeAdmissionError::PotentialImplicitAccountAdmissionFee {
                context_index: 0,
                instruction_index: 0,
                entry_index: None,
                destination_account_id: recipient.to_string(),
            }
        )
    );
    reject_potential_implicit_account_admission_fee_with(&collection, |_| true)
        .expect("an already registered recipient cannot derive account-admission fees");
}

#[test]
fn active_policy_is_bound_to_committed_genesis_hash() {
    let treasury = account(3);
    let policy = policy(&treasury);

    validate_policy_genesis_hash(&policy, &[block_hash(policy.genesis_hash)])
        .expect("matching genesis hash should validate");

    assert_eq!(
        validate_policy_genesis_hash(&policy, &[]),
        Err(ValidationFeeAdmissionError::MissingPolicyGenesis)
    );

    let wrong_genesis_hash = block_hash([8u8; 32]);
    let wrong_genesis_hash_bytes = *wrong_genesis_hash.as_ref();

    assert_eq!(
        validate_policy_genesis_hash(&policy, &[wrong_genesis_hash]),
        Err(ValidationFeeAdmissionError::WrongPolicyGenesis {
            expected_hash_hex: hex::encode(wrong_genesis_hash_bytes),
            found_hash_hex: hex::encode(policy.genesis_hash),
        })
    );
}

#[test]
fn active_policy_registry_requires_monotonic_chain() {
    let treasury = account(3);
    let first = policy(&treasury);
    let second = successor_policy(&first);
    let registry = policy_registry(&[first.clone(), second.clone()]);

    registry.validate().expect("valid policy chain");

    let mut skipped = registry.clone();
    skipped.registered_policies[1].policy.policy_version = 3;
    assert!(matches!(
        skipped.validate(),
        Err(iroha_data_model::validation_fee::ValidationFeePolicyRegistryError::UnexpectedPolicyVersion {
            expected: 2,
            found: 3,
        })
    ));

    let mut broken_previous = registry.clone();
    broken_previous.registered_policies[1]
        .policy
        .previous_policy_hash = Some([9; 32]);
    assert!(matches!(
        broken_previous.validate(),
        Err(iroha_data_model::validation_fee::ValidationFeePolicyRegistryError::BrokenPreviousPolicyHash {
            policy_version: 2,
        })
    ));
}

#[test]
fn enacted_initial_policy_remains_inactive_until_delayed_effective_height() {
    let future = policy_with_treasury_payout_lifecycle(treasury_payout_binding(
        test_contract_address(),
        b"future-policy-payout",
    ));
    let registry = policy_registry(std::slice::from_ref(&future));
    let state = crate::state::State::new_with_chain_for_testing(
        crate::state::World::default(),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
        "generic-testnet".parse().expect("chain id"),
    );
    let header = iroha_data_model::block::BlockHeader::new(
        std::num::NonZeroU64::new(9).expect("height"),
        None,
        None,
        None,
        0,
        0,
    );
    let mut block = state.block(header);
    let mut state_tx = block.transaction();
    install_policy_registry_fixture(&registry, &mut state_tx);

    assert!(
        active_policy(&state_tx)
            .expect("future initial policy is valid")
            .is_none(),
        "the mandatory 120,960-block activation delay must not halt pre-activation writes"
    );
}

#[test]
fn active_policy_lookup_rejects_the_exact_expiry_height() {
    use iroha_data_model::block::BlockHeader;

    let deployer_key = key_pair(55);
    let deployer = AccountId::new(deployer_key.public_key().clone());
    let state = crate::state::State::new_with_chain_for_testing(
        validation_fee_payout_world(&deployer),
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
        "generic-testnet".parse().expect("chain id"),
    );
    {
        let mut hashes = state.block_hashes.block();
        hashes.push_for_tests(block_hash([7; 32]));
        hashes.commit_for_tests();
    }

    let expiry_height = TEST_POLICY_EFFECTIVE_HEIGHT + 100;
    let header = BlockHeader::new(
        std::num::NonZeroU64::new(expiry_height).expect("expiry height is non-zero"),
        None,
        None,
        None,
        0,
        0,
    );
    let mut block = state.block(header);
    let mut state_tx = block.transaction();
    let policy =
        install_active_bound_validation_fee_policy(&mut state_tx, &deployer, &deployer_key);
    assert_eq!(policy.expires_after_height, Some(expiry_height));

    let error = active_policy(&state_tx)
        .expect_err("the exclusive expiry height must reject fee admission");
    assert!(
        matches!(
            error,
            TransactionRejectionReason::Validation(ValidationFail::NotPermitted(ref message))
                if message.contains("expired at height")
                    && message.contains(&expiry_height.to_string())
        ),
        "unexpected expired-policy rejection: {error:?}",
    );
}

#[test]
fn active_policy_window_rejects_expired_policy() {
    let treasury = account(3);
    let policy = policy(&treasury);

    assert!(!policy.is_active_at_height(policy.effective_from_height - 1));
    assert!(policy.is_active_at_height(policy.effective_from_height));
    let successor = successor_policy(&policy);
    assert!(!successor.is_active_at_height(successor.effective_from_height.saturating_sub(1)));
    assert!(policy.is_active_at_height(policy.expires_after_height.expect("expiry height") - 1));
    assert!(!policy.is_active_at_height(policy.expires_after_height.expect("expiry height")));
}

#[test]
fn active_policy_requires_exact_fee_and_transaction_bound_metadata() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let tx = tx(
        1,
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(&user, &fee_asset, minor_units(10), &treasury),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );

    enforce_policy(&tx, &policy).expect("valid fee-bearing transaction");
}

#[test]
fn active_policy_rejects_raw_contract_and_ivm_executables_fail_closed() {
    let treasury = account(3);
    let policy = policy(&treasury);
    let contract_call = contract_call_tx(1, metadata_for(&policy));
    let raw_ivm = ivm_tx(1, metadata_for(&policy));

    assert_eq!(
        enforce_policy(&contract_call, &policy),
        Err(ValidationFeeAdmissionError::UnsupportedExecutable)
    );
    assert_eq!(
        enforce_policy(&raw_ivm, &policy),
        Err(ValidationFeeAdmissionError::UnsupportedExecutable)
    );
}

#[test]
fn native_repo_ds_movements_fail_closed_at_top_level() {
    let initiator = account(1);
    let counterparty = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let xor = asset_definition("xor");

    let blocked = [
        (
            InstructionBox::from(RepoInstructionBox::Initiate(repo_initiate(
                "repo_ds_cash",
                &initiator,
                &counterparty,
                &fee_asset,
                &xor,
            ))),
            RepoIsi::WIRE_ID,
        ),
        (
            InstructionBox::from(RepoInstructionBox::Initiate(repo_initiate(
                "repo_ds_collateral",
                &initiator,
                &counterparty,
                &xor,
                &fee_asset,
            ))),
            RepoIsi::WIRE_ID,
        ),
        (
            InstructionBox::from(RepoInstructionBox::Reverse(repo_reverse(
                "reverse_repo_state_derived_boxed",
            ))),
            ReverseRepoIsi::WIRE_ID,
        ),
        (
            InstructionBox::from(repo_reverse("reverse_repo_state_derived_direct")),
            ReverseRepoIsi::WIRE_ID,
        ),
    ];

    for (instruction, instruction_wire_id) in blocked {
        let transaction = tx(1, vec![instruction], Metadata::default());
        assert_eq!(
            enforce_policy(&transaction, &policy),
            Err(
                ValidationFeeAdmissionError::UnsupportedNativeFeeAssetMovement {
                    context_index: 0,
                    instruction_index: 0,
                    instruction_wire_id,
                }
            )
        );
    }

    let non_ds = tx(
        1,
        vec![
            RepoInstructionBox::Initiate(repo_initiate(
                "repo_non_ds",
                &initiator,
                &counterparty,
                &xor,
                &xor,
            ))
            .into(),
        ],
        Metadata::default(),
    );
    enforce_policy(&non_ds, &policy).expect("non-DS repo remains generic");

    let margin_call = tx(
        1,
        vec![
            RepoInstructionBox::MarginCall(RepoMarginCallIsi::new(
                "repo_margin_only".parse().expect("repo agreement id"),
            ))
            .into(),
        ],
        Metadata::default(),
    );
    enforce_policy(&margin_call, &policy).expect("repo margin call has no balance effect");
}

#[test]
fn native_settlement_ds_movements_fail_closed_through_wrappers() {
    let initiator = account(1);
    let counterparty = account(2);
    let treasury = account(3);
    let multisig = account(4);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let xor = asset_definition("xor");

    let dvp = DvpIsi::new(
        "wrapped_ds_dvp".parse().expect("settlement id"),
        settlement_leg(&xor, &initiator, &counterparty),
        settlement_leg(&fee_asset, &counterparty, &initiator),
        SettlementPlan::default(),
    );
    let proved = ivm_proved_tx(
        1,
        vec![SettlementInstructionBox::Dvp(dvp).into()],
        Metadata::default(),
    );
    assert_eq!(
        enforce_policy(&proved, &policy),
        Err(
            ValidationFeeAdmissionError::UnsupportedNativeFeeAssetMovement {
                context_index: 0,
                instruction_index: 0,
                instruction_wire_id: DvpIsi::WIRE_ID,
            }
        )
    );

    let pvp = PvpIsi::new(
        "multisig_ds_pvp".parse().expect("settlement id"),
        settlement_leg(&xor, &multisig, &counterparty),
        settlement_leg(&fee_asset, &counterparty, &multisig),
        SettlementPlan::default(),
    );
    let proposed = tx(
        1,
        vec![
            MultisigPropose::new(
                multisig,
                vec![SettlementInstructionBox::Pvp(pvp).into()],
                None,
            )
            .into(),
        ],
        Metadata::default(),
    );
    assert_eq!(
        enforce_policy(&proposed, &policy),
        Err(
            ValidationFeeAdmissionError::UnsupportedNativeFeeAssetMovement {
                context_index: 1,
                instruction_index: 0,
                instruction_wire_id: PvpIsi::WIRE_ID,
            }
        )
    );

    let non_ds_dvp = DvpIsi::new(
        "wrapped_non_ds_dvp".parse().expect("settlement id"),
        settlement_leg(&xor, &initiator, &counterparty),
        settlement_leg(&xor, &counterparty, &initiator),
        SettlementPlan::default(),
    );
    let non_ds_proved = ivm_proved_tx(
        1,
        vec![SettlementInstructionBox::Dvp(non_ds_dvp).into()],
        Metadata::default(),
    );
    enforce_policy(&non_ds_proved, &policy).expect("non-DS settlement remains generic");
}

#[test]
fn opaque_trigger_artifacts_reject_native_repo_ds_movement() {
    let initiator = account(1);
    let counterparty = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let xor = asset_definition("xor");
    let trigger_id: iroha_data_model::trigger::TriggerId =
        "opaque_repo_ds_trigger".parse().expect("trigger id");
    let trigger = Trigger::new(
        trigger_id.clone(),
        Action::new(
            vec![InstructionBox::from(RepoInstructionBox::Initiate(
                repo_initiate(
                    "trigger_repo_ds",
                    &initiator,
                    &counterparty,
                    &fee_asset,
                    &xor,
                ),
            ))],
            Repeats::Indefinitely,
            initiator.clone(),
            ExecuteTriggerEventFilter::new().for_trigger(trigger_id),
        ),
    );
    let instruction_groups = std::collections::BTreeMap::from([(
        initiator,
        vec![RegisterBox::Trigger(Register::trigger(trigger)).into()],
    )]);

    assert_eq!(
        enforce_opaque_deferred_policy(&instruction_groups, &policy, None),
        Err(
            ValidationFeeAdmissionError::UnsupportedNativeFeeAssetMovement {
                context_index: 0,
                instruction_index: 0,
                instruction_wire_id: RepoIsi::WIRE_ID,
            }
        )
    );
}

#[test]
fn ivm_proved_overlay_requires_exact_validation_fee() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);

    let exact = ivm_proved_tx(
        1,
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(&user, &fee_asset, minor_units(10), &treasury),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );
    enforce_policy(&exact, &policy).expect("exact proved-IVM overlay fee should validate");

    let missing = ivm_proved_tx(
        1,
        vec![transfer(
            &user,
            &fee_asset,
            Quantity::from(1_u64),
            &recipient,
        )],
        metadata_for(&policy),
    );
    assert_eq!(
        enforce_policy(&missing, &policy),
        Err(ValidationFeeAdmissionError::MissingFee {
            required_minor_units: 10,
        })
    );

    for observed_minor_units in [9, 11] {
        let wrong = ivm_proved_tx(
            1,
            vec![
                transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
                transfer(
                    &user,
                    &fee_asset,
                    minor_units(observed_minor_units),
                    &treasury,
                ),
            ],
            metadata_for_fee_instruction(&policy, 1),
        );
        assert_eq!(
            enforce_policy(&wrong, &policy),
            Err(ValidationFeeAdmissionError::WrongFeeAmount {
                expected_minor_units: 10,
                observed_minor_units,
            })
        );
    }
}

#[test]
fn deferred_instruction_list_requires_exact_execution_time_fee() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let principal = || transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient);

    assert_eq!(
        enforce_deferred_policy(&user, &[principal()], &policy),
        Err(ValidationFeeAdmissionError::MissingMultisigFeeMarker { context_index: 0 })
    );
    let missing_fee = with_multisig_fee_marker(&policy, vec![principal()], 1, None);
    assert_eq!(
        enforce_deferred_policy(&user, &missing_fee, &policy),
        Err(ValidationFeeAdmissionError::FeeInstructionNotFound {
            instruction_index: 1,
            entry_index: None,
        })
    );
    let exact = with_multisig_fee_marker(
        &policy,
        vec![
            principal(),
            transfer(&user, &fee_asset, minor_units(10), &treasury),
        ],
        1,
        None,
    );
    enforce_deferred_policy(&user, &exact, &policy)
        .expect("deferred principal and exact fee should validate atomically");

    for observed_minor_units in [9, 11] {
        assert_eq!(
            enforce_deferred_policy(
                &user,
                &with_multisig_fee_marker(
                    &policy,
                    vec![
                        principal(),
                        transfer(
                            &user,
                            &fee_asset,
                            minor_units(observed_minor_units),
                            &treasury,
                        ),
                    ],
                    1,
                    None,
                ),
                &policy
            ),
            Err(ValidationFeeAdmissionError::WrongFeeAmount {
                expected_minor_units: 10,
                observed_minor_units,
            })
        );
    }
}

#[test]
fn deferred_multisig_marker_is_unique_policy_bound_and_batch_aware() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let principal = || transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient);
    let fee = || transfer(&user, &fee_asset, minor_units(10), &treasury);

    let mut duplicate = with_multisig_fee_marker(&policy, vec![principal(), fee()], 1, None);
    duplicate.push(
        ValidationFeeMultisigMarkerV1::new(
            policy.policy_version,
            policy.policy_hash().expect("policy hash"),
            1,
            None,
        )
        .into_instruction(),
    );
    assert_eq!(
        enforce_deferred_policy(&user, &duplicate, &policy),
        Err(ValidationFeeAdmissionError::DuplicateMultisigFeeMarkers {
            context_index: 0,
            count: 2,
        })
    );

    let malformed: InstructionBox = Log::new(
        Level::TRACE,
        "iroha:validation_fee:multisig:v1:malformed".to_owned(),
    )
    .into();
    assert_eq!(
        enforce_deferred_policy(&user, &[principal(), fee(), malformed], &policy),
        Err(ValidationFeeAdmissionError::MalformedMultisigFeeMarker {
            context_index: 0,
            instruction_index: 2,
        })
    );

    let wrong_version = vec![
        principal(),
        fee(),
        ValidationFeeMultisigMarkerV1::new(
            policy.policy_version + 1,
            policy.policy_hash().expect("policy hash"),
            1,
            None,
        )
        .into_instruction(),
    ];
    assert_eq!(
        enforce_deferred_policy(&user, &wrong_version, &policy),
        Err(
            ValidationFeeAdmissionError::WrongMultisigFeeMarkerPolicyVersion {
                expected_version: policy.policy_version,
                observed_version: policy.policy_version + 1,
            }
        )
    );

    let wrong_hash = vec![
        principal(),
        fee(),
        ValidationFeeMultisigMarkerV1::new(policy.policy_version, [0x55; 32], 1, None)
            .into_instruction(),
    ];
    assert_eq!(
        enforce_deferred_policy(&user, &wrong_hash, &policy),
        Err(
            ValidationFeeAdmissionError::WrongMultisigFeeMarkerPolicyHash {
                expected_hash_hex: hex::encode(policy.policy_hash().expect("policy hash")),
                observed_hash_hex: hex::encode([0x55; 32]),
            }
        )
    );

    let wrong_coordinate = with_multisig_fee_marker(&policy, vec![principal(), fee()], 0, None);
    assert!(matches!(
        enforce_deferred_policy(&user, &wrong_coordinate, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeBeneficiary { .. })
    ));

    let batch = TransferAssetBatch::new(vec![
        TransferAssetBatchEntry::new(user.clone(), recipient, fee_asset.clone(), 1_u64),
        TransferAssetBatchEntry::new(
            user.clone(),
            treasury.clone(),
            fee_asset.clone(),
            minor_units(10),
        ),
    ]);
    let batch_with_marker =
        with_multisig_fee_marker(&policy, vec![InstructionBox::from(batch)], 0, Some(1));
    enforce_deferred_policy(&user, &batch_with_marker, &policy)
        .expect("canonical batch-entry marker validates exact deferred fee");

    let unrelated_treasury_inflow = with_multisig_fee_marker(
        &policy,
        vec![transfer(&user, &fee_asset, minor_units(10), &treasury)],
        0,
        None,
    );
    assert_eq!(
        enforce_deferred_policy(&user, &unrelated_treasury_inflow, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeAmount {
            expected_minor_units: 0,
            observed_minor_units: 10,
        })
    );
}

#[test]
fn opaque_deferred_artifacts_reject_fee_asset_but_allow_generic_assets() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let xor = asset_definition("xor");
    let mut instruction_groups = std::collections::BTreeMap::new();
    instruction_groups.insert(
        user.clone(),
        vec![transfer(&user, &xor, Quantity::from(1_u64), &recipient)],
    );
    enforce_opaque_deferred_policy(&instruction_groups, &policy, None)
        .expect("opaque non-fee-asset artifacts remain generic");

    instruction_groups.insert(
        user.clone(),
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(&user, &fee_asset, minor_units(10), &treasury),
        ],
    );
    assert_eq!(
        enforce_opaque_deferred_policy(&instruction_groups, &policy, None),
        Err(
            ValidationFeeAdmissionError::OpaqueDeferredFeeAssetTransfer {
                execution_account_id: user.to_string(),
                instruction_index: 0,
                entry_index: None,
            }
        )
    );

    let trigger_id: iroha_data_model::trigger::TriggerId =
        "opaque_derived_ds_trigger".parse().expect("trigger id");
    let trigger = Trigger::new(
        trigger_id.clone(),
        Action::new(
            vec![
                transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
                transfer(&user, &fee_asset, minor_units(10), &treasury),
            ],
            Repeats::Indefinitely,
            user.clone(),
            ExecuteTriggerEventFilter::new().for_trigger(trigger_id),
        ),
    );
    instruction_groups.insert(
        user.clone(),
        vec![RegisterBox::Trigger(Register::trigger(trigger)).into()],
    );
    assert!(matches!(
        enforce_opaque_deferred_policy(&instruction_groups, &policy, None),
        Err(ValidationFeeAdmissionError::OpaqueDeferredFeeAssetTransfer { .. })
    ));

    let nested_trigger_id: iroha_data_model::trigger::TriggerId =
        "multisig_wrapped_opaque_ds_trigger"
            .parse()
            .expect("trigger id");
    let nested_trigger = Trigger::new(
        nested_trigger_id.clone(),
        Action::new(
            vec![
                transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
                transfer(&user, &fee_asset, minor_units(10), &treasury),
            ],
            Repeats::Indefinitely,
            user.clone(),
            ExecuteTriggerEventFilter::new().for_trigger(nested_trigger_id),
        ),
    );
    let multisig = account(4);
    instruction_groups.insert(
        user.clone(),
        vec![
            MultisigPropose::new(
                multisig.clone(),
                vec![RegisterBox::Trigger(Register::trigger(nested_trigger)).into()],
                None,
            )
            .into(),
        ],
    );
    assert!(matches!(
        enforce_opaque_deferred_policy(&instruction_groups, &policy, None),
        Err(ValidationFeeAdmissionError::OpaqueDeferredFeeAssetTransfer { .. })
    ));

    let proposal_instructions = vec![
        transfer(&multisig, &fee_asset, Quantity::from(1_u64), &recipient),
        transfer(&multisig, &fee_asset, minor_units(10), &treasury),
    ];
    let proposal_hash = HashOf::new(&proposal_instructions);
    let approve = MultisigApprove::new(multisig.clone(), proposal_hash);
    let approve_instruction: InstructionBox = approve.clone().into();

    let assert_indirect_approval_rejected = |instructions: Vec<InstructionBox>| {
        let mut visited = std::collections::BTreeSet::new();
        let mut resolver = |candidate: &MultisigApprove| {
            (candidate == &approve).then(|| (multisig.clone(), proposal_instructions.clone()))
        };
        assert!(matches!(
            reject_opaque_deferred_approval_effects_with(
                &user,
                &instructions,
                &fee_asset,
                &mut visited,
                0,
                &mut resolver,
            ),
            Err(ValidationFeeAdmissionError::OpaqueDeferredFeeAssetTransfer { .. })
        ));
    };
    assert_indirect_approval_rejected(vec![approve_instruction.clone()]);
    assert_indirect_approval_rejected(vec![
        MultisigPropose::new(account(5), vec![approve_instruction.clone()], None).into(),
    ]);

    let approval_trigger_id: iroha_data_model::trigger::TriggerId =
        "opaque_multisig_approval_trigger"
            .parse()
            .expect("trigger id");
    let approval_trigger = Trigger::new(
        approval_trigger_id.clone(),
        Action::new(
            vec![approve_instruction],
            Repeats::Indefinitely,
            user.clone(),
            ExecuteTriggerEventFilter::new().for_trigger(approval_trigger_id),
        ),
    );
    assert_indirect_approval_rejected(vec![
        RegisterBox::Trigger(Register::trigger(approval_trigger)).into(),
    ]);
}

#[test]
fn opaque_treasury_payout_exception_is_direct_source_and_authority_bound() {
    let binding = treasury_payout_binding(test_contract_address(), b"bound-pool");
    let treasury = binding.treasury_account_id.clone();
    let recipient = account(2);
    let other = account(7);
    let policy = policy_with_treasury_payout_lifecycle(binding);
    let fee_asset = policy_fee_asset(&policy);

    let direct_payout = std::collections::BTreeMap::from([(
        treasury.clone(),
        vec![transfer(
            &treasury,
            &fee_asset,
            Quantity::from(1_u64),
            &recipient,
        )],
    )]);
    assert_eq!(
        enforce_opaque_deferred_policy(&direct_payout, &policy, None),
        Err(
            ValidationFeeAdmissionError::OpaqueDeferredFeeAssetTransfer {
                execution_account_id: treasury.to_string(),
                instruction_index: 0,
                entry_index: None,
            }
        ),
        "a payout exemption must not apply without a verified runtime origin",
    );
    enforce_opaque_deferred_policy(&direct_payout, &policy, Some(&treasury))
        .expect("a verified contract-subject treasury may make its enacted-lifecycle payout");

    let wrong_authority = std::collections::BTreeMap::from([(
        other.clone(),
        vec![transfer(
            &treasury,
            &fee_asset,
            Quantity::from(1_u64),
            &recipient,
        )],
    )]);
    assert!(matches!(
        enforce_opaque_deferred_policy(&wrong_authority, &policy, Some(&treasury)),
        Err(ValidationFeeAdmissionError::OpaqueDeferredFeeAssetTransfer {
            execution_account_id,
            ..
        }) if execution_account_id == other.to_string()
    ));

    let wrong_source = std::collections::BTreeMap::from([(
        treasury.clone(),
        vec![transfer(
            &other,
            &fee_asset,
            Quantity::from(1_u64),
            &recipient,
        )],
    )]);
    assert!(matches!(
        enforce_opaque_deferred_policy(&wrong_source, &policy, Some(&treasury)),
        Err(ValidationFeeAdmissionError::OpaqueDeferredFeeAssetTransfer { .. })
    ));

    let nested = MultisigPropose::new(
        treasury.clone(),
        vec![transfer(
            &treasury,
            &fee_asset,
            Quantity::from(1_u64),
            &recipient,
        )],
        None,
    );
    let nested_group =
        std::collections::BTreeMap::from([(treasury.clone(), vec![InstructionBox::from(nested)])]);
    assert!(matches!(
        enforce_opaque_deferred_policy(&nested_group, &policy, Some(&treasury)),
        Err(ValidationFeeAdmissionError::OpaqueDeferredFeeAssetTransfer { .. })
    ));
}
