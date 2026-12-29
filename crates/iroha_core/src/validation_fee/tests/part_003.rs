#[test]
fn treasury_payout_effect_plan_rejects_every_unbound_substitution() {
    let binding = treasury_payout_binding(test_contract_address(), b"bound-pool");
    let treasury = binding.treasury_account_id.clone();
    let canonical = canonical_treasury_payout_plan(&binding, Quantity::from(20_u64));
    let canonical_groups =
        std::collections::BTreeMap::from([(treasury.clone(), canonical.clone())]);
    let canonical_ordered = ordered_treasury_payout_plan(&binding, &canonical);
    validate_treasury_payout_effect_plan(&canonical_groups, &canonical_ordered, &binding)
        .expect("the exact six-transfer plan is accepted");

    let mut missing = canonical.clone();
    missing.pop();
    assert_treasury_payout_plan_rejected_for_plan(&binding, &treasury, missing);

    let mut extra = canonical.clone();
    extra.push(canonical[5].clone());
    assert_treasury_payout_plan_rejected_for_plan(&binding, &treasury, extra);

    let mut reordered = canonical_ordered.clone();
    reordered.swap(0, 1);
    assert_treasury_payout_plan_mismatch(&binding, &canonical_groups, &reordered);

    let mut wrong_batch = canonical.clone();
    wrong_batch[0] = transfer(
        &treasury,
        &binding.sbd_asset_id,
        Quantity::from(2_u64),
        &binding.pool_vault_account_id,
    );
    assert_treasury_payout_plan_rejected_for_plan(&binding, &treasury, wrong_batch);

    let mut wrong_sbd_asset = canonical.clone();
    wrong_sbd_asset[0] = transfer(
        &treasury,
        &binding.xor_asset_id,
        binding.batch_sbd.clone(),
        &binding.pool_vault_account_id,
    );
    assert_treasury_payout_plan_rejected_for_plan(&binding, &treasury, wrong_sbd_asset);

    let mut wrong_vault = canonical.clone();
    wrong_vault[1] = transfer(
        &account(7),
        &binding.xor_asset_id,
        Quantity::from(20_u64),
        &treasury,
    );
    assert_treasury_payout_plan_rejected_for_plan(&binding, &treasury, wrong_vault);

    for outside_bound in [3_u64, 101_u64] {
        let out_of_bounds = canonical_treasury_payout_plan(&binding, Quantity::from(outside_bound));
        assert_treasury_payout_plan_rejected_for_plan(&binding, &treasury, out_of_bounds);
    }

    let mut wrong_validator = canonical.clone();
    wrong_validator[2] = transfer(
        &treasury,
        &binding.xor_asset_id,
        Quantity::from(5_u64),
        &account(7),
    );
    assert_treasury_payout_plan_rejected_for_plan(&binding, &treasury, wrong_validator);

    let mut wrong_final_amount = canonical.clone();
    wrong_final_amount[5] = transfer(
        &treasury,
        &binding.xor_asset_id,
        Quantity::from(4_u64),
        &binding.recipients[3].account_id,
    );
    assert_treasury_payout_plan_rejected_for_plan(&binding, &treasury, wrong_final_amount);

    let mut changed_shares = binding.clone();
    changed_shares.recipients[0].share = "0.20".parse().expect("changed share");
    changed_shares.recipients[1].share = "0.30".parse().expect("changed share");
    assert_treasury_payout_plan_mismatch(&changed_shares, &canonical_groups, &canonical_ordered);

    let other_authority = account(7);
    let wrong_authority_groups =
        std::collections::BTreeMap::from([(other_authority.clone(), canonical.clone())]);
    let wrong_authority_ordered = canonical
        .iter()
        .cloned()
        .map(|instruction| (other_authority.clone(), instruction))
        .collect::<Vec<_>>();
    assert_treasury_payout_plan_mismatch(
        &binding,
        &wrong_authority_groups,
        &wrong_authority_ordered,
    );

    let mut split_groups =
        std::collections::BTreeMap::from([(treasury.clone(), canonical[..5].to_vec())]);
    split_groups.insert(other_authority.clone(), vec![canonical[5].clone()]);
    let mut split_ordered = canonical_ordered;
    split_ordered[5].0 = other_authority;
    assert_treasury_payout_plan_mismatch(&binding, &split_groups, &split_ordered);
}

#[test]
fn opaque_deferred_unresolved_multisig_approval_fails_closed_against_state_mutation() {
    let user = account(1);
    let multisig = account(4);
    let fee_asset = fee_asset();
    let proposal_hash = HashOf::new(&Vec::<InstructionBox>::new());
    let approve = MultisigApprove::new(multisig.clone(), proposal_hash);
    let approve_instruction: InstructionBox = approve.clone().into();
    let mut visited = std::collections::BTreeSet::new();
    let mut resolver =
        |_candidate: &MultisigApprove| -> Option<(AccountId, Vec<InstructionBox>)> { None };

    assert_eq!(
        reject_opaque_deferred_approval_effects_with(
            &user,
            &[approve_instruction],
            &fee_asset,
            &mut visited,
            0,
            &mut resolver,
        ),
        Err(
            ValidationFeeAdmissionError::UnresolvedOpaqueDeferredMultisigApproval {
                account_id: multisig.to_string(),
                instructions_hash_hex: hex::encode(approve.instructions_hash.as_ref()),
            }
        )
    );
}

#[test]
fn missing_fee_is_rejected() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let tx = tx(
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
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::MissingFee {
            required_minor_units: 10
        })
    );
}

#[test]
fn ivm_proved_axt_without_overlay_fee_fails_closed() {
    let treasury = account(3);
    let policy = policy(&treasury);
    let tx = ivm_proved_tx(1, Vec::new(), Metadata::default());

    assert_eq!(
        enforce_policy(&tx, &policy),
        Ok(()),
        "the signed overlay alone cannot observe an AXT-carried DS effect"
    );
    assert_eq!(
        reject_ivm_proved_completed_axt_effects(1),
        Err(ValidationFeeAdmissionError::OpaqueIvmProvedAxtEffects {
            completed_envelopes: 1,
        })
    );
}

#[test]
fn ivm_proved_axt_with_exact_overlay_fee_still_fails_closed() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let tx = ivm_proved_tx(
        1,
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(
                &user,
                &fee_asset,
                minor_units(TEST_VALIDATION_FEE_MINOR_UNITS),
                &treasury,
            ),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );

    assert_eq!(
        enforce_policy(&tx, &policy),
        Ok(()),
        "the explicit signed overlay fee is exact"
    );
    assert_eq!(
        reject_ivm_proved_completed_axt_effects(1),
        Err(ValidationFeeAdmissionError::OpaqueIvmProvedAxtEffects {
            completed_envelopes: 1,
        }),
        "an exact overlay fee cannot cover opaque AXT DS effects"
    );
}

#[test]
fn typed_treasury_payout_policy_cannot_name_a_signable_treasury() {
    let mut policy = policy_with_treasury_payout_lifecycle(treasury_payout_binding(
        test_contract_address(),
        b"bound-pool",
    ));
    policy.treasury_account_id = account(7);
    assert_eq!(
        policy.policy_invariant_error(),
        Some("validation-fee treasury payout contract subject must equal the policy treasury")
    );
}

#[test]
fn treasury_payout_is_exempt_when_enacted_policy_lists_class() {
    use iroha_data_model::{
        block::BlockHeader,
        nexus::DataSpaceId,
        prelude::{Account, AssetDefinition, Domain},
        smart_contract::ContractAddress,
    };
    let deployer_key = key_pair(55);
    let deployer = AccountId::new(deployer_key.public_key().clone());
    let domain_id = DomainId::try_new("contracts", "universal").expect("domain id");
    let domain = Domain::new(domain_id).build(&deployer);
    let fee_domain = Domain::new(DomainId::try_new("fees", "paynet").expect("fee-asset domain id"))
        .build(&deployer);
    let mut accounts = vec![Account::new(deployer.clone()).build(&deployer)];
    accounts.extend((2..=7).map(|seed| Account::new(account(seed)).build(&deployer)));
    let fee_definition = AssetDefinition::new(
        fee_asset(),
        NumericSpec::fractional(u32::from(TEST_VALIDATION_FEE_ASSET_SCALE)),
    )
    .build(&deployer);
    let xor_definition = AssetDefinition::new(
        xor_asset(),
        NumericSpec::fractional(u32::from(TEST_VALIDATION_FEE_ASSET_SCALE)),
    )
    .build(&deployer);
    let world = crate::state::World::with(
        [domain, fee_domain],
        accounts,
        [fee_definition, xor_definition],
    );
    let state = crate::state::State::new_with_chain_for_testing(
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
        "generic-testnet".parse().expect("chain id"),
    );
    {
        let mut hashes = state.block_hashes.block();
        hashes.push_for_tests(block_hash([7; 32]));
        hashes.commit_for_tests();
    }

    let header = BlockHeader::new(
        std::num::NonZeroU64::new(TEST_POLICY_EFFECTIVE_HEIGHT)
            .expect("test policy effective height is non-zero"),
        None,
        None,
        None,
        0,
        0,
    );
    let mut block = state.block(header);
    let mut state_tx = block.transaction();
    let deployment_permission: iroha_data_model::permission::Permission =
        iroha_executor_data_model::permission::smart_contract::CanRegisterSmartContractCode.into();
    crate::smartcontracts::Execute::execute(
        iroha_data_model::isi::Grant::account_permission(deployment_permission, deployer.clone()),
        &deployer,
        &mut state_tx,
    )
    .expect("grant contract lifecycle authority");
    let (code, manifest) = minimal_bound_contract_artifact();
    let code_hash =
        crate::smartcontracts::code::register_code_bytes(&deployer, code.clone(), &mut state_tx)
            .expect("register contract bytes");
    crate::smartcontracts::code::register_manifest(
        &deployer,
        manifest.signed(&deployer_key),
        &mut state_tx,
    )
    .expect("register signed contract manifest");
    let contract_address = ContractAddress::derive(
        iroha_config::parameters::defaults::common::chain_discriminant(),
        &deployer,
        0,
        DataSpaceId::UNIVERSAL,
    )
    .expect("contract address");
    crate::smartcontracts::code::activate_instance(
        &deployer,
        contract_address.clone(),
        code_hash,
        &mut state_tx,
    )
    .expect("activate contract instance");

    let binding = treasury_payout_binding(contract_address.clone(), &code);
    let treasury = binding.treasury_account_id.clone();
    crate::smartcontracts::Execute::execute(
        Register::account(Account::new(treasury.clone())),
        &deployer,
        &mut state_tx,
    )
    .expect("register immutable contract subject account");
    let policy = policy_with_treasury_payout_lifecycle(binding.clone());
    let mut wrong_code_binding = binding.clone();
    wrong_code_binding.code_hash[0] ^= 0xff;
    let wrong_code_policy = policy_with_treasury_payout_lifecycle(wrong_code_binding);
    let wrong_code_registry = policy_registry(std::slice::from_ref(&wrong_code_policy));
    install_policy_registry_fixture(&wrong_code_registry, &mut state_tx);
    let wrong_code_error = active_policy(&state_tx)
        .expect_err("the governed binding cannot name another SHA-256 artifact");
    assert!(
        matches!(wrong_code_error, TransactionRejectionReason::Validation(
            ValidationFail::NotPermitted(ref message)
        ) if message.contains("deployed code hash differs from the enacted binding")),
        "unexpected governed code-hash rejection: {wrong_code_error:?}",
    );

    let registry = policy_registry(std::slice::from_ref(&policy));
    install_policy_registry_fixture(&registry, &mut state_tx);

    active_policy(&state_tx)
        .expect("read active policy")
        .expect("policy is active");
    let runtime = crate::executor::ContractRuntimeExecutionContext {
        contract_address: contract_address.clone(),
        contract_subject: treasury.clone(),
        contract_alias: None,
        entrypoint: binding.entrypoint.to_string(),
    };
    let instructions = canonical_treasury_payout_plan(&binding, Quantity::from(20_u64));
    let ordered = ordered_treasury_payout_plan(&binding, &instructions);
    let groups = std::collections::BTreeMap::from([(treasury.clone(), instructions.clone())]);
    for rejected_origin in [
        None,
        Some(crate::executor::ContractRuntimeExecutionContext {
            contract_address: runtime.contract_address.clone(),
            contract_subject: runtime.contract_subject.clone(),
            contract_alias: None,
            entrypoint: "swap_quote_for_base".to_owned(),
        }),
        Some(crate::executor::ContractRuntimeExecutionContext {
            contract_address: test_contract_address(),
            contract_subject: test_contract_address().subject_id(),
            contract_alias: None,
            entrypoint: binding.entrypoint.to_string(),
        }),
    ] {
        let origin = rejected_origin
            .as_ref()
            .map(|context| OpaqueDeferredRuntimeOrigin::new(context, &code));
        assert_not_permitted_contains(
            enforce_opaque_deferred_instruction_groups(&groups, &ordered, &mut state_tx, origin),
            "opaque deferred executable derived a policy fee-asset transfer",
            "direct execution, a wrong entrypoint, and another address must not use credit",
        );
    }
    assert_eq!(
        enforce_opaque_deferred_instruction_groups(
            &std::collections::BTreeMap::new(),
            &[],
            &mut state_tx,
            Some(OpaqueDeferredRuntimeOrigin::scheduled_time_trigger(
                &runtime, &code,
            )),
        )
        .expect("a bound pool may report no payout when no batch is available"),
        OpaqueDeferredValidationOutcome::NoOp,
    );
    let payout_credit_minor_units =
        quantity_to_minor_units(&binding.batch_sbd, policy.ds_scale, usize::MAX)
            .expect("payout batch must fit the policy minor-unit domain");
    let payout_credit = ValidationFeeCredit::from_policy_minor_units(
        treasury.clone(),
        policy_fee_asset(&policy),
        policy.ds_scale,
        payout_credit_minor_units,
    )
    .expect("convert payout credit into nominal quantity");
    commit_validation_fee_credit(&mut state_tx, Some(&payout_credit))
        .expect("seed consensus validation-fee credit");
    let (_, asset_binding_key) = validation_fee_credit_state_keys(&state_tx, &treasury)
        .expect("resolve treasury credit paths");
    let valid_asset_binding = state_tx
        .world
        .smart_contract_state
        .get(&asset_binding_key)
        .expect("credit commit must bind its fee asset")
        .clone();
    state_tx
        .world
        .smart_contract_state
        .remove(asset_binding_key.clone());
    assert!(matches!(
        read_validation_fee_credit_balance(&state_tx, &payout_credit),
        Err(ValidationFeeAdmissionError::MalformedCreditAssetBinding { .. })
    ));
    state_tx
        .world
        .smart_contract_state
        .insert(asset_binding_key.clone(), vec![0xFF]);
    assert!(matches!(
        read_validation_fee_credit_balance(&state_tx, &payout_credit),
        Err(ValidationFeeAdmissionError::MalformedCreditAssetBinding { .. })
    ));
    state_tx
        .world
        .smart_contract_state
        .insert(asset_binding_key, valid_asset_binding);
    let wrong_asset_credit = ValidationFeeCredit::from_policy_minor_units(
        treasury.clone(),
        asset_definition("unrelated_ds_successor"),
        policy.ds_scale,
        1,
    )
    .expect("convert wrong-asset fixture credit");
    assert!(matches!(
        read_validation_fee_credit_balance(&state_tx, &wrong_asset_credit),
        Err(ValidationFeeAdmissionError::CreditAssetBindingMismatch { .. })
    ));
    let expected_credit_key =
        validation_fee_credit_state_key_for_address(&runtime.contract_address);
    assert_eq!(
        validation_fee_credit_state_keys(&state_tx, &treasury)
            .expect("resolve treasury credit path")
            .0,
        expected_credit_key,
        "native credit must use the same immutable contract-address scope as IVM state"
    );
    assert!(
        expected_credit_key
            .as_ref()
            .ends_with("/AvailableValidationFeeCredit")
    );
    let retired_key: StatePath = expected_credit_key
        .as_ref()
        .replace(
            "AvailableValidationFeeCredit",
            "AvailableValidationFeeMinorUnits",
        )
        .parse()
        .expect("retired credit path remains a syntactically valid state path");
    assert!(
        !is_validation_fee_credit_state_key(&retired_key),
        "the first release must not reserve or decode the retired fixed-width leaf"
    );

    let canonical_credit_state = state_tx
        .world
        .smart_contract_state
        .get(&expected_credit_key)
        .expect("credit commit must write its state value")
        .clone();
    let record: StateValueRecordV1 = norito::decode_from_bytes(&canonical_credit_state)
        .expect("credit must use a state-value record");
    assert_eq!(record.atoms.len(), 1);
    assert_eq!(
        decode_validation_fee_credit_state_value(&canonical_credit_state)
            .expect("decode canonical nominal credit"),
        payout_credit.amount
    );

    state_tx.world.smart_contract_state.insert(
        expected_credit_key.clone(),
        norito::to_bytes(&100_i64).expect("encode retired primitive state value"),
    );
    assert_malformed_credit_balance(
        read_validation_fee_credit_balance(&state_tx, &payout_credit),
        "retired primitive credit state value",
    );
    state_tx
        .world
        .smart_contract_state
        .remove(expected_credit_key.clone());
    state_tx.world.smart_contract_state.insert(
        retired_key.clone(),
        norito::to_bytes(&100_i64).expect("encode retired fixed-width credit leaf"),
    );
    assert_malformed_credit_balance(
        read_validation_fee_credit_balance(&state_tx, &payout_credit),
        "retired fixed-width credit leaf",
    );
    state_tx.world.smart_contract_state.remove(retired_key);

    let mut noncanonical_record = canonical_credit_state.clone();
    noncanonical_record.push(0);
    state_tx
        .world
        .smart_contract_state
        .insert(expected_credit_key.clone(), noncanonical_record);
    assert_malformed_credit_balance(
        read_validation_fee_credit_balance(&state_tx, &payout_credit),
        "noncanonical credit record",
    );

    let mut wrong_schema_record = record.clone();
    wrong_schema_record.schema_hash[0] ^= 1;
    state_tx.world.smart_contract_state.insert(
        expected_credit_key.clone(),
        norito::to_bytes(&wrong_schema_record).expect("encode wrong-schema state record"),
    );
    assert_malformed_credit_balance(
        read_validation_fee_credit_balance(&state_tx, &payout_credit),
        "wrong credit record schema",
    );

    let wrong_scale: Quantity = "0.001".parse().expect("canonical scale-three quantity");
    state_tx.world.smart_contract_state.insert(
        expected_credit_key.clone(),
        encode_validation_fee_credit_state_value(&wrong_scale)
            .expect("encode schema-bound wrong-scale credit"),
    );
    assert!(matches!(
        read_validation_fee_credit_balance(&state_tx, &payout_credit),
        Err(ValidationFeeAdmissionError::CreditAmountOutsideAssetSpec {
            amount,
            allowed_scale: 2,
            ..
        }) if amount == wrong_scale
    ));

    let wrong_policy_scale = ValidationFeeCredit::from_policy_minor_units(
        treasury.clone(),
        policy_fee_asset(&policy),
        policy.ds_scale - 1,
        10,
    )
    .expect("construct mismatched policy-scale fixture");
    state_tx
        .world
        .smart_contract_state
        .insert(expected_credit_key.clone(), canonical_credit_state.clone());
    assert!(matches!(
        read_validation_fee_credit_balance(&state_tx, &wrong_policy_scale),
        Err(
            ValidationFeeAdmissionError::CreditAssetNumericSpecMismatch {
                expected_scale: 1,
                observed_scale: Some(2),
                ..
            }
        )
    ));

    let excessive_debit_minor_units = payout_credit_minor_units
        .checked_mul(2)
        .expect("fixture debit must fit minor-unit domain");
    let excessive_debit = ValidationFeeCredit::from_policy_minor_units(
        treasury.clone(),
        policy_fee_asset(&policy),
        policy.ds_scale,
        excessive_debit_minor_units,
    )
    .expect("construct underflow fixture");
    let excessive_debit_amount = payout_credit
        .amount
        .checked_add(&payout_credit.amount)
        .expect("fixture debit must fit nominal quantity");
    assert!(matches!(
        consume_validation_fee_credit(&mut state_tx, &excessive_debit),
        Err(ValidationFeeAdmissionError::InsufficientCreditBalance {
            available,
            requested,
        }) if available == payout_credit.amount && requested == excessive_debit_amount
    ));

    let wide: Quantity = "18446744073709551616"
        .parse()
        .expect("canonical credit above u64::MAX");
    state_tx.world.smart_contract_state.insert(
        expected_credit_key.clone(),
        encode_validation_fee_credit_state_value(&wide).expect("encode wide nominal credit"),
    );
    let one_tenth_credit = ValidationFeeCredit::from_policy_minor_units(
        treasury.clone(),
        policy_fee_asset(&policy),
        policy.ds_scale,
        TEST_VALIDATION_FEE_MINOR_UNITS,
    )
    .expect("construct one-tenth credit");
    commit_validation_fee_credit(&mut state_tx, Some(&one_tenth_credit))
        .expect("accumulated nominal credit may exceed the u64 policy-scalar domain");
    assert_eq!(
        read_validation_fee_credit_balance(&state_tx, &payout_credit)
            .expect("read accumulated wide credit"),
        "18446744073709551616.1"
            .parse::<Quantity>()
            .expect("canonical accumulated wide credit")
    );

    let mut maximum_bytes = vec![0xff_u8; iroha_primitives::numeric::MAX_MANTISSA_BYTES];
    *maximum_bytes.last_mut().expect("non-empty mantissa") = 0x7f;
    let maximum_mantissa = iroha_primitives::bigint::BigInt::from_twos_bytes(&maximum_bytes)
        .expect("maximum signed 512-bit mantissa");
    let maximum: Quantity = maximum_mantissa
        .to_string()
        .parse()
        .expect("maximum non-negative quantity");
    state_tx.world.smart_contract_state.insert(
        expected_credit_key.clone(),
        encode_validation_fee_credit_state_value(&maximum).expect("encode maximum credit"),
    );
    let overflow = commit_validation_fee_credit(&mut state_tx, Some(&one_tenth_credit))
        .expect_err("credit addition must reject Quantity overflow");
    assert!(
        matches!(overflow, TransactionRejectionReason::Validation(
            ValidationFail::NotPermitted(ref message)
        ) if message.contains(&maximum.to_string()) && message.contains("additional 0.1")),
        "overflow diagnostics must retain exact quantities: {overflow:?}"
    );
    assert_eq!(
        read_validation_fee_credit_balance(&state_tx, &payout_credit)
            .expect("failed addition must leave maximum credit unchanged"),
        maximum
    );
    state_tx
        .world
        .smart_contract_state
        .insert(expected_credit_key, canonical_credit_state);
    state_tx.apply();

    {
        let mut failed_signed_transaction = block.transaction();
        let exact_fee_credit = ValidationFeeCredit::from_policy_minor_units(
            treasury.clone(),
            policy_fee_asset(&policy),
            policy.ds_scale,
            TEST_VALIDATION_FEE_MINOR_UNITS,
        )
        .expect("convert exact policy fee into nominal quantity");
        commit_validation_fee_credit(&mut failed_signed_transaction, Some(&exact_fee_credit))
            .expect("stage exact transaction-bound fee credit");
        let staged_credit = payout_credit
            .amount
            .checked_add(&exact_fee_credit.amount)
            .expect("staged fixture credit must fit nominal quantity");
        assert_eq!(
            read_validation_fee_credit_balance(&failed_signed_transaction, &payout_credit,)
                .expect("read staged fee credit"),
            staged_credit
        );
        // Simulate a later transaction/data-trigger failure: no staged credit is applied.
    }

    {
        let mut failed_trigger_transaction = block.transaction();
        assert_eq!(
            read_validation_fee_credit_balance(&failed_trigger_transaction, &payout_credit)
                .expect("read credit after failed signed transaction"),
            payout_credit.amount,
            "a failed signed transaction must not create fee credit"
        );
        assert_eq!(
            enforce_opaque_deferred_instruction_groups(
                &groups,
                &ordered,
                &mut failed_trigger_transaction,
                Some(OpaqueDeferredRuntimeOrigin::scheduled_time_trigger(
                    &runtime, &code,
                )),
            )
            .expect("matching runtime may stage an exactly credited payout"),
            OpaqueDeferredValidationOutcome::Apply
        );
        assert_eq!(
            read_validation_fee_credit_balance(&failed_trigger_transaction, &payout_credit,)
                .expect("read staged debit"),
            Quantity::zero(),
            "the validator stages the debit in the trigger subtransaction"
        );
        failed_trigger_transaction
            .world
            .smart_contract_state
            .insert(
                "ValidationFeeFinalLegRollbackSentinel"
                    .parse()
                    .expect("rollback sentinel key"),
                vec![1],
            );
        // Simulate failure of the sixth (final validator) transfer: dropping this
        // subtransaction must roll back the pool-state artifact and native credit debit.
    }

    let mut successful_trigger_transaction = block.transaction();
    assert_eq!(
        read_validation_fee_credit_balance(&successful_trigger_transaction, &payout_credit)
            .expect("read rolled-back debit"),
        payout_credit.amount,
        "a failed trigger subtransaction must roll its staged credit debit back"
    );
    assert!(
        successful_trigger_transaction
            .world
            .smart_contract_state
            .get(
                &"ValidationFeeFinalLegRollbackSentinel"
                    .parse::<StatePath>()
                    .expect("rollback sentinel key")
            )
            .is_none(),
        "a final-leg failure must roll back staged pool state as well as credit",
    );

    let altered_code = [code.as_slice(), &[0_u8]].concat();
    assert_not_permitted_contains(
        enforce_opaque_deferred_instruction_groups(
            &groups,
            &ordered,
            &mut successful_trigger_transaction,
            Some(OpaqueDeferredRuntimeOrigin::scheduled_time_trigger(
                &runtime,
                &altered_code,
            )),
        ),
        "opaque deferred executable derived a policy fee-asset transfer",
        "altered runtime code must not receive the payout exception",
    );

    let wrong_runtime = crate::executor::ContractRuntimeExecutionContext {
        contract_address: contract_address.clone(),
        contract_subject: deployer,
        contract_alias: None,
        entrypoint: binding.entrypoint.to_string(),
    };
    assert!(
        enforce_opaque_deferred_instruction_groups(
            &groups,
            &ordered,
            &mut successful_trigger_transaction,
            Some(OpaqueDeferredRuntimeOrigin::scheduled_time_trigger(
                &wrong_runtime,
                &code,
            )),
        )
        .is_err(),
        "a signable runtime authority must not inherit the contract-subject exception"
    );

    assert_eq!(
        enforce_opaque_deferred_instruction_groups(
            &groups,
            &ordered,
            &mut successful_trigger_transaction,
            Some(OpaqueDeferredRuntimeOrigin::scheduled_time_trigger(
                &runtime, &code,
            )),
        )
        .expect("matching active contract runtime may make its direct treasury payout"),
        OpaqueDeferredValidationOutcome::Apply
    );
    assert_eq!(
        read_validation_fee_credit_balance(&successful_trigger_transaction, &payout_credit)
            .expect("read consumed validation-fee credit"),
        Quantity::zero(),
        "matching payout consumes exactly its policy-minor-unit debit"
    );
    successful_trigger_transaction.apply();

    let mut exhausted_credit_transaction = block.transaction();
    assert_eq!(
        enforce_opaque_deferred_instruction_groups(
            &groups,
            &ordered,
            &mut exhausted_credit_transaction,
            Some(OpaqueDeferredRuntimeOrigin::scheduled_time_trigger(
                &runtime, &code,
            )),
        )
        .expect("insufficient reserved credit is a legitimate atomic no-op"),
        OpaqueDeferredValidationOutcome::NoOp
    );
    assert_eq!(
        enforce_opaque_deferred_instruction_groups(
            &std::collections::BTreeMap::new(),
            &[],
            &mut exhausted_credit_transaction,
            Some(OpaqueDeferredRuntimeOrigin::scheduled_time_trigger(
                &runtime, &code,
            )),
        )
        .expect("an empty bound tick is a legitimate no-op"),
        OpaqueDeferredValidationOutcome::NoOp
    );
}

#[test]
fn active_policy_admission_rejects_completed_ivm_proved_axt() {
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

    let header = BlockHeader::new(
        std::num::NonZeroU64::new(TEST_POLICY_EFFECTIVE_HEIGHT)
            .expect("test policy effective height is non-zero"),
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
    assert_eq!(
        active_policy(&state_tx)
            .expect("active policy lookup succeeds")
            .expect("bound policy is active"),
        policy
    );

    let error = enforce_ivm_proved_completed_axt_admission(1, &state_tx)
        .expect_err("active policy must reject opaque IvmProved AXT effects");
    assert!(
        matches!(error, ValidationFail::NotPermitted(ref message)
            if message.contains("proof-carrying AXT is disabled")
                && message.contains("not represented in the signed overlay")),
        "unexpected active-policy AXT rejection: {error:?}"
    );
}

#[test]
fn fee_bearing_transaction_requires_signed_fee_instruction_coordinate() {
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
        metadata_for(&policy),
    );

    assert_eq!(
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::MissingFeeInstructionCoordinate)
    );
}

#[test]
fn dangling_fee_batch_entry_coordinate_is_rejected() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let mut metadata = metadata_for(&policy);
    metadata.insert(
        Name::from_str(VALIDATION_FEE_TRANSFER_ENTRY_INDEX_METADATA_KEY).expect("metadata key"),
        Json::new(0u64),
    );
    let tx = tx(
        1,
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(&user, &fee_asset, minor_units(10), &treasury),
        ],
        metadata,
    );

    assert_eq!(
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::MalformedFeeInstructionMetadata)
    );
}

#[test]
fn non_authority_source_transfer_requires_context_authority_fee() {
    let authority = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let delegated_source = account(4);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);

    let missing_fee_tx = tx(
        1,
        vec![transfer(
            &delegated_source,
            &fee_asset,
            Quantity::from(1_u64),
            &recipient,
        )],
        metadata_for(&policy),
    );
    assert_eq!(
        enforce_policy(&missing_fee_tx, &policy),
        Err(ValidationFeeAdmissionError::MissingFee {
            required_minor_units: 10,
        })
    );

    let exact_fee_tx = tx(
        1,
        vec![
            transfer(
                &delegated_source,
                &fee_asset,
                Quantity::from(1_u64),
                &recipient,
            ),
            transfer(&authority, &fee_asset, minor_units(10), &treasury),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );
    enforce_policy(&exact_fee_tx, &policy)
        .expect("context authority-paid aggregate fee should validate");
}

#[test]
fn unrelated_treasury_inflow_does_not_inflate_transaction_bound_fee_credit() {
    let user = account(1);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let transaction = tx(
        1,
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &treasury),
            transfer(
                &user,
                &fee_asset,
                minor_units(TEST_VALIDATION_FEE_MINOR_UNITS),
                &treasury,
            ),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );

    assert_eq!(
        enforce_policy_with_credit(&transaction, &policy)
            .expect("principal inflow plus exact coordinate must validate"),
        TEST_VALIDATION_FEE_MINOR_UNITS,
        "only the exact signed fee coordinate becomes spendable fee credit"
    );
}

#[test]
fn underpayment_and_overpayment_are_rejected() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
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
                transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
                transfer(&user, &fee_asset, minor_units(observed), &treasury),
            ],
            metadata_for_fee_instruction(&policy, 1),
        );

        assert_eq!(enforce_policy(&tx, &policy), Err(expected_error));
    }
}

#[test]
fn duplicate_fee_instructions_are_rejected_as_ambiguous() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let tx = tx(
        1,
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(&user, &fee_asset, minor_units(5), &treasury),
            transfer(&user, &fee_asset, minor_units(5), &treasury),
        ],
        metadata_for(&policy),
    );

    assert_eq!(
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::DuplicateFeeInstructions { count: 2 })
    );
}

#[test]
fn signed_fee_coordinate_treats_additional_treasury_transfer_as_qualifying() {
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
            transfer(&user, &fee_asset, Quantity::from(1_u64), &treasury),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );

    assert_eq!(
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeAmount {
            expected_minor_units: 20,
            observed_minor_units: 10,
        })
    );
}

#[test]
fn wrong_treasury_or_wrong_asset_fee_is_rejected() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let wrong_treasury = account(4);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let xor = asset_definition("xor");

    let wrong_treasury_tx = tx(
        1,
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(&user, &fee_asset, minor_units(10), &wrong_treasury),
        ],
        metadata_for_fee_instruction(&policy, 1),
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
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(&user, &xor, minor_units(10), &treasury),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );
    assert_eq!(
        enforce_policy(&wrong_asset_tx, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeAsset {
            instruction_index: 1,
            entry_index: None,
        })
    );
}

#[test]
fn signed_fee_coordinate_rejects_fee_not_paid_by_transaction_authority() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let sponsor = account(4);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);
    let tx = tx(
        1,
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(&sponsor, &fee_asset, minor_units(10), &treasury),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );

    assert_eq!(
        enforce_policy(&tx, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeSource {
            instruction_index: 1,
            entry_index: None,
        })
    );
}

#[test]
fn fee_transfer_is_not_recursively_charged() {
    let user = account(1);
    let recipient = account(2);
    let treasury = account(3);
    let policy = policy(&treasury);
    let fee_asset = policy_fee_asset(&policy);

    let exact_fee_tx = tx(
        1,
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(&user, &fee_asset, minor_units(10), &treasury),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );
    enforce_policy(&exact_fee_tx, &policy).expect("fee instruction is not recursively charged");

    let recursively_charged_tx = tx(
        1,
        vec![
            transfer(&user, &fee_asset, Quantity::from(1_u64), &recipient),
            transfer(&user, &fee_asset, minor_units(20), &treasury),
        ],
        metadata_for_fee_instruction(&policy, 1),
    );
    assert_eq!(
        enforce_policy(&recursively_charged_tx, &policy),
        Err(ValidationFeeAdmissionError::WrongFeeAmount {
            expected_minor_units: 10,
            observed_minor_units: 20,
        })
    );
}
