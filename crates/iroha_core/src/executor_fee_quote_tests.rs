#[test]
fn successful_claim_fee_exempt_draft_returns_zero_quote_in_direct_mode() {
    let (world, mut nexus, pipeline, mut payload) = multi_component_fee_quote_fixture();
    let fee_asset = nexus.fees.fee_asset_id.clone();
    payload.fee_payment = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            fee_asset.clone(),
            Quantity::from(9_u32),
        )],
        None,
    );
    let authority_literal = payload.authority.to_string();
    nexus
        .fees
        .successful_claim_fee_exempt_authorities
        .try_insert(payload.authority.clone())
        .expect("fixture fee exemption");
    payload.metadata.insert(
        SORA_V2_CLAIM_TX_HASH_METADATA_KEY
            .parse()
            .expect("claim hash metadata key"),
        Json::new("ab".repeat(32)),
    );
    payload.metadata.insert(
        SORA_NEXUS_CLAIM_RECIPIENT_METADATA_KEY
            .parse()
            .expect("claim recipient metadata key"),
        Json::new(authority_literal),
    );
    payload.instructions = vec![InstructionBox::from(Mint::asset_quantity(
        1_u32,
        AssetId::new(fee_asset, payload.authority.clone()),
    ))]
    .into();
    assert_direct_fee_exempt_draft(&(world), &nexus, &pipeline, payload);
}
#[test]
fn successful_claim_fee_exemption_uses_exact_account_identity() {
    let (_, mut nexus, _, payload) = multi_component_fee_quote_fixture();
    let authority = payload.authority;
    let (other_authority, _) = gen_account_in("fee_quote_other");
    assert!(!successful_claim_fee_authority_allowed(
        &nexus.fees,
        &authority
    ));
    nexus
        .fees
        .successful_claim_fee_exempt_authorities
        .try_insert(authority.clone())
        .expect("fixture fee exemption");
    assert!(successful_claim_fee_authority_allowed(
        &nexus.fees,
        &authority
    ));
    assert!(!successful_claim_fee_authority_allowed(
        &nexus.fees,
        &other_authority
    ));
}

fn original_claim_fee_payload(
    authority: AccountId,
    asset: AssetDefinitionId,
    recipient_literal: String,
    recipient: AccountId,
) -> TransactionPayload {
    let mut payload = TransactionBuilder::new(
        executor_test_network_id(b"original-claim-fee"),
        authority,
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Mint::asset_quantity(1_u32, AssetId::new(asset, recipient))])
    .into_payload()
    .unwrap();
    payload.metadata.insert(
        SORA_V2_CLAIM_TX_HASH_METADATA_KEY.parse().unwrap(),
        Json::new("ab".repeat(32)),
    );
    payload.metadata.insert(
        SORA_NEXUS_CLAIM_RECIPIENT_METADATA_KEY.parse().unwrap(),
        Json::new(recipient_literal),
    );
    payload
}

#[test]
fn original_claim_metadata_refusal_defers_fee_quote_and_retries_exact_payload() {
    use crate::execution_attempt::ExecutionAttemptError;
    let (world, authority, _, _, _) = sns_permission_original_world();
    let world = component_world_for_testing(world);
    let mut nexus = iroha_config::parameters::actual::Nexus::default();
    nexus.fees.base_fee = Quantity::from(2_u32);
    let pipeline = Pipeline::default();
    let asset = nexus.fees.fee_asset_id.clone();
    let payload = original_claim_fee_payload(
        authority.clone(),
        asset,
        authority.to_string(),
        authority.clone(),
    );
    nexus
        .fees
        .successful_claim_fee_exempt_authorities
        .try_insert(authority)
        .expect("fixture fee exemption");
    let original = payload.clone();
    author_component_fee_policy(&world, &nexus.fees);
    let quote = || {
        quote_nexus_fee_admission_draft(
            &world.view(),
            &nexus,
            &pipeline,
            &crate::gas::DEFAULT_ZK_GAS,
            &payload,
            &iroha_test_samples::sample_account_witness(&payload.authority),
            50,
            None, /* World-only pre-genesis fee fixture */
            2,
            Some(DataSpaceId::UNIVERSAL),
        )
    };
    assert!(quote().unwrap().quote.charges.is_empty());
    // Probe the original claim reader directly as well as its complete fee-quote caller.
    // Otherwise an earlier root-scope decode refusal could mask an erased claim refusal.
    let original_reader = norito::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 32),
        || {
            successful_claim_fee_exempt_payload(&world.view(), &nexus.fees, &payload, 50)
                .unwrap_err()
        },
    );
    assert_eq!(
        original_reader.reason(),
        ivm::error::ExecutionDeferral::ActiveMemoryCapacity
    );
    let error = norito::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 32),
        || quote().unwrap_err(),
    );
    assert!(
        matches!(error, ExecutionAttemptError::Deferred(ref reason)
        if reason.reason() == ivm::error::ExecutionDeferral::ActiveMemoryCapacity),
        "original claim metadata refusal became a completed fee verdict: {error:?}"
    );
    assert_eq!(payload, original);
    assert!(quote().unwrap().quote.charges.is_empty());
}

#[test]
fn original_claim_alias_refusal_after_metadata_defers_fee_quote_and_retries() {
    use crate::execution_attempt::ExecutionAttemptError;
    let (world, authority, recipient, record_key, record_bytes) = sns_permission_original_world();
    let world = component_world_for_testing(world);
    let mut nexus = iroha_config::parameters::actual::Nexus::default();
    nexus
        .fees
        .successful_claim_fee_exempt_authorities
        .try_insert(authority.clone())
        .expect("fixture fee exemption");
    let asset = nexus.fees.fee_asset_id.clone();
    let payload =
        original_claim_fee_payload(authority, asset, "customer@fi.universal".into(), recipient);
    let original = payload.clone();
    let pipeline = Pipeline::default();
    author_component_fee_policy(&world, &nexus.fees);
    let quote = || {
        quote_nexus_fee_admission_draft(
            &world.view(),
            &nexus,
            &pipeline,
            &crate::gas::DEFAULT_ZK_GAS,
            &payload,
            &iroha_test_samples::sample_account_witness(&payload.authority),
            50,
            None, /* World-only pre-genesis fee fixture */
            2,
            Some(DataSpaceId::UNIVERSAL),
        )
    };
    assert!(quote().unwrap().quote.charges.is_empty());
    // Measure both real call prefixes. The direct claim reader consumes the two
    // metadata strings; its fee-quote caller first consumes the immutable root scope.
    let prefix_fits = |limit, include_root| {
        norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, limit, 32),
            || {
                if include_root && !root_fees::permits_public_exemption(&world.view())? {
                    return Ok(false);
                }
                metadata_string(&payload.metadata, SORA_V2_CLAIM_TX_HASH_METADATA_KEY).and_then(
                    |hash| {
                        metadata_string(&payload.metadata, SORA_NEXUS_CLAIM_RECIPIENT_METADATA_KEY)
                            .map(|recipient| hash.is_some() && recipient.is_some())
                    },
                )
            },
        )
    };
    let minimum_prefix = |include_root| {
        let (mut lower, mut upper) = (0, 65_536);
        assert!(prefix_fits(upper, include_root).expect("completed fixture operation"));
        while lower < upper {
            let middle = lower + (upper - lower) / 2;
            if matches!(prefix_fits(middle, include_root), Ok(true)) {
                upper = middle;
            } else {
                lower = middle + 1;
            }
        }
        assert!(prefix_fits(lower, include_root).expect("completed fixture operation"));
        lower
    };
    let metadata_prefix = minimum_prefix(false);
    let original_reader = norito::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, metadata_prefix, 32),
        || {
            successful_claim_fee_exempt_payload(&world.view(), &nexus.fees, &payload, 50)
                .unwrap_err()
        },
    );
    assert_eq!(
        original_reader.reason(),
        ivm::error::ExecutionDeferral::ActiveMemoryCapacity
    );
    let quote_prefix = minimum_prefix(true);
    let error = norito::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, quote_prefix, 32),
        || quote().unwrap_err(),
    );
    assert!(
        matches!(error, ExecutionAttemptError::Deferred(ref reason)
        if reason.reason() == ivm::error::ExecutionDeferral::ActiveMemoryCapacity),
        "original SNS read refusal became a completed fee verdict: {error:?}"
    );
    assert_eq!(
        world.smart_contract_state.view().get(&record_key),
        Some(&record_bytes)
    );
    assert_eq!(payload, original);
    assert!(quote().unwrap().quote.charges.is_empty());
}

#[test]
fn claim_metadata_absence_malformed_and_empty_values_remain_completed() {
    let mut metadata = Metadata::default();
    assert_eq!(metadata_string(&metadata, "claim").unwrap(), None);
    for raw in [Json::new(7_u32), Json::new(" \n\t "), Json::new(false)] {
        metadata.insert("claim".parse().unwrap(), raw);
        assert_eq!(metadata_string(&metadata, "claim").unwrap(), None);
    }
    metadata.insert("claim".parse().unwrap(), Json::new("  exact original  "));
    assert_eq!(
        metadata_string(&metadata, "claim").unwrap(),
        Some("exact original".into())
    );
}

#[test]
fn original_claim_fee_admission_latches_refusal_before_debit_and_publication() {
    let authority = ALICE_ID.clone();
    let fee_asset = AssetDefinitionId::parse_address_literal(
        &iroha_config::parameters::defaults::nexus::fees::fee_asset_id(),
    )
    .unwrap();
    let mut world = World::with_assets(
        [],
        [Account::new(authority.clone()).build(&authority)],
        [AssetDefinition::numeric(
            fee_asset.clone(),
            "network XOR",
            iroha_data_model::asset::AssetBalancePolicy::Global,
            None,
        )
        .build(&authority)],
        [Asset::new(
            AssetId::new(fee_asset.clone(), authority.clone()),
            Quantity::from(100_u32),
        )],
        [],
    );
    seed_test_asset_supply(&mut world, &fee_asset);
    let mut fees = iroha_config::parameters::actual::Nexus::default().fees;
    fees.successful_claim_fee_exempt_authorities
        .try_insert(authority.clone())
        .expect("fixture fee exemption");
    author_component_fee_policy(&world, &fees);
    let state = state_after_genesis(world);
    let mut payload = original_claim_fee_payload(
        authority.clone(),
        fee_asset.clone(),
        authority.to_string(),
        authority.clone(),
    );
    payload.domain = iroha_data_model::transaction::TransactionDomain::Network(state.network_id);
    let transaction = TransactionBuilder::from_payload(payload)
        .unwrap()
        .sign(ALICE_KEYPAIR.private_key());
    let original_state = crate::snapshot::canonical_state_snapshot_bytes(&state);
    let original_transaction = transaction.encode();
    let header = BlockHeader::new(
        nonzero!(2_u64),
        Some(state.view().latest_block_hash().unwrap()),
        None,
        50,
        0,
    );
    let mut block = state.block(header);
    let payer = AssetId::new(fee_asset, authority.clone());
    let marker = DomainId::try_new("refused_claim", "universal").unwrap();
    {
        let mut attempt = block.transaction();
        assert!(!is_initial_genesis_context(&attempt));
        let error = norito::with_decode_limits_scope(
            norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 32),
            || {
                validate_transaction_fee_admission(
                    &mut attempt,
                    &crate::executor::ExecutionFeeInput::new(&transaction),
                )
                .unwrap_err()
            },
        );
        assert!(matches!(error, ValidationFail::InternalError(_)));
        assert_eq!(
            attempt.borrow_execution_deferral().unwrap().reason(),
            ivm::error::ExecutionDeferral::ActiveMemoryCapacity
        );
        assert_eq!(
            attempt.world.assets().get(&payer).unwrap().as_ref(),
            &Quantity::from(100_u32)
        );
        // Even an erroneous later apply must abandon semantic writes under the sticky refusal.
        attempt.world.domains.insert(
            marker.clone(),
            Domain::new(marker.clone()).build(&authority),
        );
        attempt.apply();
    }
    assert!(block.world.domains.get(&marker).is_none());
    assert_eq!(
        block.world.assets().get(&payer).unwrap().as_ref(),
        &Quantity::from(100_u32)
    );
    drop(block);
    assert_eq!(
        crate::snapshot::canonical_state_snapshot_bytes(&state),
        original_state
    );
    assert_eq!(transaction.encode(), original_transaction);
    let mut retry_block = state.block(header);
    let mut retry = retry_block.transaction();
    validate_transaction_fee_admission(
        &mut retry,
        &crate::executor::ExecutionFeeInput::new(&transaction),
    )
    .unwrap();
    assert!(!retry.is_execution_deferred());
    assert_eq!(
        retry.world.assets().get(&payer).unwrap().as_ref(),
        &Quantity::from(100_u32)
    );
}

#[test]
fn original_network_xor_pin_refusal_defers_quote_and_retries_same_parameter() {
    use crate::execution_attempt::ExecutionAttemptError;
    let (world, nexus, pipeline, payload) = multi_component_fee_quote_fixture();
    let parameter_id = iroha_data_model::parameter::system::SumeragiNposParameters::parameter_id();
    let original = world
        .view()
        .parameters()
        .custom()
        .get(&parameter_id)
        .unwrap()
        .payload()
        .clone();
    author_component_fee_policy(&world, &nexus.fees);
    let quote = || {
        quote_nexus_fee_admission_draft(
            &world.view(),
            &nexus,
            &pipeline,
            &crate::gas::DEFAULT_ZK_GAS,
            &payload,
            &iroha_test_samples::sample_account_witness(&payload.authority),
            50,
            None, /* World-only pre-genesis fee fixture */
            2,
            Some(DataSpaceId::UNIVERSAL),
        )
    };
    let expected = quote().unwrap();
    let refused = norito::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 32),
        || quote().unwrap_err(),
    );
    assert!(
        matches!(refused, ExecutionAttemptError::Deferred(ref reason)
        if reason.reason() == ivm::error::ExecutionDeferral::ActiveMemoryCapacity),
        "{refused:?}"
    );
    assert_eq!(
        world
            .view()
            .parameters()
            .custom()
            .get(&parameter_id)
            .unwrap()
            .payload(),
        &original
    );
    assert_eq!(quote().unwrap(), expected);
}

#[test]
fn transfer_pricing_draft_selects_one_teu_and_bounds_a_decimal_width_cycle() {
    use iroha_config::parameters::defaults::nexus::fees;

    let (mut world, mut nexus, pipeline, mut payload) = multi_component_fee_quote_fixture();
    // The reference is a transfer from an existing signer. A first-use
    // controller write is extra work and should be charged separately.
    let key = iroha_test_samples::sample_account_key(&payload.authority).expect("fixture key");
    world.record_account_controllers_for_tests([
        iroha_data_model::account::AccountController::single(key),
    ]);
    payload.time_to_live_ms = Some(nonzero!(120_000_u64));
    nexus.fees.base_fee = fees::base_fee();
    nexus.fees.per_instruction_fee = fees::per_instruction_fee();
    nexus.fees.per_byte_fee = fees::per_byte_fee();
    nexus.fees.per_gas_unit_fee = fees::per_gas_unit_fee();
    author_component_fee_policy(&world, &nexus.fees);
    let mut world = world.block();
    let payer = AssetId::new(nexus.fees.fee_asset_id.clone(), payload.authority.clone());
    let transfer = |amount: Quantity| -> Executable {
        vec![InstructionBox::from(Transfer::asset_quantity(
            payer.clone(),
            amount,
            nexus.fees.fee_sink_account_id.clone(),
        ))]
        .into()
    };
    let witness = iroha_test_samples::sample_account_witness(&payload.authority);
    let draft = |world: &crate::state::WorldBlock<'_>, payload: &TransactionPayload| {
        quote_nexus_fee_admission_draft(
            world,
            &nexus,
            &pipeline,
            &crate::gas::DEFAULT_ZK_GAS,
            payload,
            &witness,
            0,
            None,
            1,
            Some(DataSpaceId::UNIVERSAL),
        )
    };
    let strict = |world: &crate::state::WorldBlock<'_>, payload: &TransactionPayload| {
        quote_nexus_fee_admission_payload(
            world,
            &nexus,
            &pipeline,
            &crate::gas::DEFAULT_ZK_GAS,
            payload,
            &witness,
            0,
            None,
            1,
            Some(DataSpaceId::UNIVERSAL),
        )
    };
    let empty = payload.fee_payment.clone();
    payload.instructions = transfer(1_000_u32.into());
    let reference = draft(&world, &payload).unwrap();
    payload.fee_payment = reference.recommended_intent;
    assert_eq!(
        u64::try_from(fee_metered_draft_bytes(&payload, &witness).unwrap()).unwrap(),
        fees::TRANSFER_EQUIVALENT_BYTES
    );
    assert_eq!(
        reference.quote.charges[0].max_bound,
        fees::transfer_equivalent_unit_fee()
    );
    assert_eq!(strict(&world, &payload).unwrap(), reference.quote);
    let one_teu = payload.fee_payment.clone();

    // Ordinary transfers at every one- through nine-byte signed width
    // should reach an exact fixed point with or without a nonce.
    for nonce in [None, Some(nonzero!(1_u32))] {
        for shift in [0_u32, 7, 15, 23, 31, 39, 47, 55, 63] {
            let mut ordinary = payload.clone();
            ordinary.nonce = nonce;
            ordinary.instructions = transfer((1_u64 << shift).into());
            ordinary.fee_payment = empty.clone();
            let priced = draft(&world, &ordinary).unwrap();
            ordinary.fee_payment = priced.recommended_intent;
            assert_eq!(strict(&world, &ordinary).unwrap(), priced.quote);
        }
    }

    // Do not reseed a caller's already stable, fully funded intent.
    payload.fee_payment = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            nexus.fees.fee_asset_id.clone(),
            "0.100547395".parse().unwrap(),
        )],
        None,
    );
    assert_eq!(fee_metered_draft_bytes(&payload, &witness).unwrap(), 551);
    assert_eq!(
        draft(&world, &payload).unwrap().recommended_intent,
        payload.fee_payment
    );

    // Exercise the fee meter with a 19-byte signed mantissa (10^44),
    // adding 17 bytes to the reference transfer. At 568 bytes the fee
    // needs only three bytes. At 567 the smaller fee needs four again.
    payload.instructions = transfer(format!("1{}", "0".repeat(44)).parse().unwrap());
    payload.fee_payment = one_teu;
    assert_eq!(fee_metered_draft_bytes(&payload, &witness).unwrap(), 565);
    payload.fee_payment = empty.clone();
    let bounded = draft(&world, &payload).unwrap();
    let cap: Quantity = "0.1036493".parse().unwrap();
    assert_eq!(bounded.quote.charges[0].max_bound, cap);
    assert_eq!(
        bounded.recommended_intent.charge_limits()[0].max_amount,
        cap
    );
    payload.fee_payment = bounded.recommended_intent.clone();
    assert_eq!(fee_metered_draft_bytes(&payload, &witness).unwrap(), 567);
    let actual = strict(&world, &payload).unwrap();
    assert_eq!(actual.charges[0].max_bound.to_string(), "0.103466835");
    assert_eq!(
        draft(&world, &payload).unwrap().recommended_intent,
        bounded.recommended_intent
    );
    payload.fee_payment = fee_intent_with_exact_bounds(&empty, &actual.charges);
    assert_eq!(fee_metered_draft_bytes(&payload, &witness).unwrap(), 568);
    let refused =
        crate::execution_attempt::expect_completed_rejection(strict(&world, &payload).unwrap_err());
    assert_eq!(refused.code(), FeeRejectionCode::SignedLimitExceeded);

    // Enough for the final debit but not the higher signed limit.
    world
        .public_lane_stake_reserves
        .insert(payer, "999999.8965".parse().unwrap());
    payload.fee_payment = empty;
    let refused =
        crate::execution_attempt::expect_completed_rejection(draft(&world, &payload).unwrap_err());
    assert_eq!(refused.code(), FeeRejectionCode::AuthorityPayerInsufficient);
}

#[test]
fn transfer_pricing_draft_bounds_a_sponsored_decimal_width_cycle() {
    let (state, transaction, beneficiary, custody, _, asset, program, _) =
        sponsored_pipeline_fee_fixture(None);
    let mut nexus = iroha_config::parameters::actual::Nexus::default();
    nexus.fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    nexus.fees.fee_asset_id = asset.clone();
    nexus.fees.sponsor_vault_custody_account_id = custody;
    author_component_fee_policy(&state.world, &nexus.fees);
    let mut block = state.block(BlockHeader::new(nonzero!(10_u64), None, None, 500, 0));
    let mut tx = block.transaction_for_callback_testing();
    install_fee_fixture_network_currency(&mut tx, &asset);
    let world = tx.world();
    let pipeline = Pipeline::default();
    let witness = iroha_test_samples::sample_account_witness(&beneficiary);
    let mut payload = transaction.payload().clone();
    let draft = |payload: &TransactionPayload| {
        quote_nexus_fee_admission_draft(
            world,
            &nexus,
            &pipeline,
            &crate::gas::DEFAULT_ZK_GAS,
            payload,
            &witness,
            500,
            None,
            10,
            Some(DataSpaceId::UNIVERSAL),
        )
    };
    let strict = |payload: &TransactionPayload| {
        quote_nexus_fee_admission_payload(
            world,
            &nexus,
            &pipeline,
            &crate::gas::DEFAULT_ZK_GAS,
            payload,
            &witness,
            500,
            None,
            10,
            Some(DataSpaceId::UNIVERSAL),
        )
    };
    // Log length changes both gas and bytes. Metadata changes just the byte
    // charge. Cross a boundary where the larger fee has a shorter mantissa.
    for (len, pad) in (1..=5).flat_map(|len| (1..=40).map(move |pad| (len, pad))) {
        payload.instructions =
            vec![InstructionBox::from(Log::new(Level::INFO, "x".repeat(len)))].into();
        payload
            .metadata
            .insert("padding".parse().unwrap(), Json::new("p".repeat(pad)));
        payload.fee_payment = FeePaymentIntent::sponsor(program.clone(), 1, Vec::new(), None);
        let bounded = draft(&payload).expect("funded sponsored quote");
        payload.fee_payment = bounded.recommended_intent.clone();
        let actual = strict(&payload).expect("recommended sponsor intent must pass admission");
        let cap = &bounded.quote.charges[0].max_bound;
        if *cap == actual.charges[0].max_bound {
            continue;
        }
        assert!(fee_exceeds_limit(cap, &actual.charges[0].max_bound));
        assert_eq!(
            bounded.quote.debit_source,
            FeeDebitSource::SponsorProgram(program.clone())
        );
        assert_eq!(bounded.quote.program_revision, Some(1));
        assert_eq!(&payload.fee_payment.charge_limits()[0].max_amount, cap);
        assert_eq!(
            draft(&payload).unwrap().recommended_intent,
            payload.fee_payment
        );
        payload.fee_payment = fee_intent_with_exact_bounds(&payload.fee_payment, &actual.charges);
        let refused =
            crate::execution_attempt::expect_completed_rejection(strict(&payload).unwrap_err());
        assert_eq!(refused.code(), FeeRejectionCode::SignedLimitExceeded);
        return;
    }
    panic!("expected a sponsored decimal-width cycle");
}

#[test]
fn swap_output_keeps_the_real_zero_balance_and_signed_limits() {
    let (world, nexus, pipeline, mut payload) = swap_output::fixture();
    let view = world.view();
    let witness = iroha_test_samples::sample_account_witness(&payload.authority);
    let xor = AssetId::new(nexus.fees.fee_asset_id.clone(), payload.authority.clone());
    let gas = payload.fee_payment.gas_limit();
    payload.fee_payment = FeePaymentIntent::authority(Vec::new(), gas);
    let draft = quote_nexus_fee_admission_draft(
        &view,
        &nexus,
        &pipeline,
        &crate::gas::DEFAULT_ZK_GAS,
        &payload,
        &witness,
        0,
        None,
        1,
        Some(DataSpaceId::UNIVERSAL),
    )
    .unwrap();
    assert_eq!(draft.quote.authority_balances[&xor], Quantity::zero());
    assert_eq!(draft.quote.charges[0].max_bound, Quantity::from(2_u32));
    assert_eq!(
        draft.quote.swap_input.as_ref().unwrap().amount,
        Quantity::from(5_u32)
    );
    let signed_quote = |payment| {
        let mut request = payload.clone();
        request.fee_payment = payment;
        let signed = TransactionBuilder::from_payload(request)
            .unwrap()
            .sign(ALICE_KEYPAIR.private_key());
        quote_nexus_fee_admission(
            &view,
            &nexus,
            &pipeline,
            &crate::gas::DEFAULT_ZK_GAS,
            &signed,
            0,
            None,
            1,
            Some(DataSpaceId::UNIVERSAL),
        )
    };
    assert_eq!(signed_quote(draft.recommended_intent).unwrap(), draft.quote);
    let under = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            xor.definition,
            Quantity::one(),
        )],
        gas,
    );
    let error =
        crate::execution_attempt::expect_completed_rejection(signed_quote(under).unwrap_err());
    assert_eq!(error.code(), FeeRejectionCode::SignedLimitExceeded);
}

#[test]
fn swap_output_charges_the_actual_fee_once_or_refuses_the_overlay() {
    let (world, nexus, pipeline, mut payload) = swap_output::fixture();
    let payer = AssetId::new(nexus.fees.fee_asset_id.clone(), payload.authority.clone());
    // The signed ceiling is deliberately higher than the actual two-XOR debit.
    payload.fee_payment = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            payer.definition.clone(),
            Quantity::from(3_u32),
        )],
        payload.fee_payment.gas_limit(),
    );
    let signed = TransactionBuilder::from_payload(payload)
        .unwrap()
        .sign(ALICE_KEYPAIR.private_key());
    let state = state_for_testing(world);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, 1000, 0));
    for (opening, received, expected) in [
        ("0", "5.123456789", Some("3.123456789")),
        ("0", "2", Some("0")),
        ("0", "1.999999999", None),
        // Spending the opening XOR down to zero must fail even if the asset is removed.
        ("1", "1", None),
        ("1", "1.999999999", None),
        ("1", "2", Some("1")),
        // Funding up front keeps normal fee semantics.
        ("2", "1", Some("1")),
    ] {
        let mut tx = block.transaction_for_fastpq_testing(Hash::from(signed.hash_as_entrypoint()));
        tx.current_entrypoint_index = Some(0);
        tx.current_network_entrypoint_hash = Some(signed.hash_as_entrypoint());
        tx.current_tx_hash = Some(signed.hash());
        tx.current_lane_id = Some(iroha_model_base::topology::LaneId::SINGLE);
        tx.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
        assert!(test_asset_balance(&tx, &payer).is_zero());
        if opening != "0" {
            Mint::asset_quantity(opening.parse::<Quantity>().unwrap(), payer.clone())
                .execute(&BOB_ID, &mut tx)
                .unwrap();
        }
        let input = ExecutionFeeInput::new(&signed);
        let admission = evaluate_nexus_fee_admission_payload(
            &tx.world,
            &nexus,
            &nexus.fees,
            &pipeline,
            &crate::gas::DEFAULT_ZK_GAS,
            FeeQuoteSubject::Execution(&input),
            1000,
            2,
            Some(DataSpaceId::UNIVERSAL),
            true,
        )
        .unwrap();
        let floor = admission.swap_floor(&tx.world);
        assert_eq!(floor.is_some(), opening != "2");
        drop(admission);
        // Stage just the output credit. The production router and pool run separately
        // in the contract suite. The fee owner and balance reads below are real.
        Mint::asset_quantity(received.parse::<Quantity>().unwrap(), payer.clone())
            .execute(&BOB_ID, &mut tx)
            .unwrap();
        let result = crate::executor::Executor::settle_live_transaction_fees(
            &mut tx,
            signed.authority(),
            &signed,
            0,
            0,
            fee_metered_bytes(&signed).unwrap(),
            None,
            None,
            false,
        )
        .and_then(|()| floor.map_or(Ok(()), |floor| floor.check(&tx.world)));
        if let Some(net) = expected {
            result.unwrap();
            assert_eq!(
                tx.pending_nexus_fee_receipt.as_ref().unwrap().fee_amount,
                Quantity::from(2_u32)
            );
            assert_eq!(
                test_asset_balance(&tx, &payer),
                net.parse::<Quantity>().unwrap()
            );
        } else {
            assert!(result.is_err(), "opening {opening}, received {received}");
        }
        // Drop the whole attempt, including any failed fee movement.
    }
}

#[test]
fn fee_quote_discovers_pipeline_gas_and_matches_strict_signed_payload_quote() {
    let (world, nexus, pipeline, mut payload) = multi_component_fee_quote_fixture();
    let world = world.block();
    let draft = quote_nexus_fee_admission_draft(
        &world,
        &nexus,
        &pipeline,
        &crate::gas::DEFAULT_ZK_GAS,
        &payload,
        &iroha_test_samples::sample_account_witness(&payload.authority),
        0,
        None, /* World-only pre-genesis fee fixture */
        1,
        Some(DataSpaceId::UNIVERSAL),
    )
    .expect("draft quote");
    assert_eq!(
        draft
            .quote
            .charges
            .iter()
            .map(|charge| charge.kind)
            .collect::<Vec<_>>(),
        vec![FeeChargeKind::Nexus, FeeChargeKind::PipelineGas]
    );
    payload.fee_payment = draft.recommended_intent.clone();
    let strict = quote_nexus_fee_admission_payload(
        &world,
        &nexus,
        &pipeline,
        &crate::gas::DEFAULT_ZK_GAS,
        &payload,
        &iroha_test_samples::sample_account_witness(&payload.authority),
        0,
        None, /* World-only pre-genesis fee fixture */
        1,
        Some(DataSpaceId::UNIVERSAL),
    )
    .expect("strict quote for exact recommended intent");
    assert_eq!(strict, draft.quote);
    assert_eq!(strict.authority_balances.len(), 2);
    assert_eq!(strict.authority_charge_assets.len(), 2);
}

#[test]
fn warm_global_fee_read_still_checks_funding_and_original_decode_refusals() {
    let (world, signer, authority, destination, _, asset, _) = pipeline_fee_world_fixture();
    let payer = AssetId::new(asset.clone(), authority.clone());
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.fee_asset_id = asset.clone();
    fees.base_fee = Quantity::from(2_u32);
    fees.per_byte_fee = Quantity::zero();
    fees.per_instruction_fee = Quantity::zero();
    fees.per_gas_unit_fee = Quantity::zero();
    author_component_fee_policy(&world, &fees);
    let currency = iroha_data_model::parameter::system::SumeragiNposParameters {
        xor_asset_definition_id: asset.clone(),
        ..Default::default()
    };
    let mut parameters = crate::state::parameter_cell_block_for_testing(&world).unwrap();
    crate::state::set_parameter_cell_for_testing(
        &mut parameters,
        iroha_data_model::parameter::Parameter::Custom(currency.into_custom_parameter()),
        world.sccp_committee_generations.allocation_budget(),
    )
    .unwrap();
    parameters.commit();
    let state = state_for_testing(world);
    let transaction = TransactionBuilder::new(
        executor_test_network_id(b"global-fee-read"),
        authority,
        FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                asset,
                fees.base_fee.clone(),
            )],
            None,
        ),
    )
    .with_instructions([Transfer::asset_quantity(payer.clone(), 1_u32, destination)])
    .sign(signer.private_key());
    let input = ExecutionFeeInput::new(&transaction);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, 1000, 0));
    let mut tx = block.transaction();
    assert!(input.global_fees.get().is_none());
    validate_transaction_fee_admission(&mut tx, &input).unwrap();
    assert!(input.global_fees.get().is_some());
    validate_transaction_fee_admission(&mut tx, &input).unwrap();
    tx.world
        .public_lane_stake_reserves
        .insert(payer.clone(), Quantity::from(999_999_u32));
    let error = validate_transaction_fee_admission(&mut tx, &input).unwrap_err();
    assert!(
        matches!(error, ValidationFail::NotPermitted(reason) if reason.contains("insufficient"))
    );
    assert_eq!(
        test_asset_balance(&tx, &payer),
        Quantity::from(1_000_000_u32)
    );
    let refused = norito::with_decode_limits_scope(
        norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, 32),
        || validate_transaction_fee_admission(&mut tx, &input),
    );
    assert!(refused.is_err());
    assert!(
        tx.borrow_execution_deferral()
            .unwrap()
            .decode_refusal()
            .is_some()
    );
    drop(tx);
    let mut retry = block.transaction();
    let retry_input = ExecutionFeeInput::new(&transaction);
    assert!(retry_input.global_fees.get().is_none());
    validate_transaction_fee_admission(&mut retry, &retry_input).unwrap();
}

#[test]
fn fixed_nexus_fee_preserves_wide_decimals_and_requires_all_variable_rates_to_be_zero() {
    let mut fees = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    fees.base_fee = "340282366920938463463374607431768211456.001"
        .parse()
        .unwrap();
    fees.per_byte_fee = Quantity::zero();
    fees.per_instruction_fee = Quantity::zero();
    fees.per_gas_unit_fee = Quantity::zero();
    assert!(std::ptr::eq(
        fixed_nexus_fee(&fees).unwrap(),
        &fees.base_fee
    ));
    assert_eq!(
        compute_nexus_fee_amount(&fees, 500, 1, u64::MAX).unwrap(),
        fees.base_fee
    );

    for index in 0..3 {
        let mut variable = fees.clone();
        let price = "0.001".parse::<Quantity>().unwrap();
        match index {
            0 => variable.per_byte_fee = price.clone(),
            1 => variable.per_instruction_fee = price.clone(),
            _ => variable.per_gas_unit_fee = price.clone(),
        }
        assert!(fixed_nexus_fee(&variable).is_none());
        assert_eq!(
            compute_nexus_fee_amount(&variable, 1, 1, 1).unwrap(),
            fees.base_fee.checked_add(&price).unwrap()
        );
    }
}

#[test]
fn projected_fee_admission_only_elides_a_fully_funded_nexus_quote() {
    let (world, nexus, pipeline, mut payload) = multi_component_fee_quote_fixture();
    let mut direct = pipeline.clone();
    direct.gas.accepted_assets.clear();
    let asset = nexus.fees.fee_asset_id.clone();
    let payer = AssetId::new(asset.clone(), payload.authority.clone());
    payload.instructions = vec![InstructionBox::from(Transfer::asset_quantity(
        payer.clone(),
        1_u32,
        BOB_ID.clone(),
    ))]
    .into();
    let witness = iroha_test_samples::sample_account_witness(&payload.authority);
    let project = |world: &crate::state::WorldBlock<'_>,
                   payload: &TransactionPayload,
                   pipeline: &Pipeline| {
        project_fee_admission(
            world,
            &nexus,
            &nexus.fees,
            pipeline,
            &crate::gas::DEFAULT_ZK_GAS,
            FeeQuoteSubject::Draft {
                payload,
                witness: &witness,
            },
            0,
            1,
            Some(DataSpaceId::UNIVERSAL),
            true,
            Some(|| None),
            |admission| Some(admission.into_quote()),
        )
    };
    let mut overlay = world.block();
    let intent = |max| {
        FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                asset.clone(),
                max,
            )],
            None,
        )
    };
    overlay
        .public_lane_stake_reserves
        .insert(payer.clone(), Quantity::from(999_998_u32));
    payload.fee_payment = intent(nexus.fees.base_fee.clone());
    assert_eq!(project(&overlay, &payload, &direct).unwrap(), None);
    overlay
        .public_lane_stake_reserves
        .insert(payer.clone(), Quantity::from(999_999_u32));
    let error = crate::execution_attempt::expect_completed_rejection(
        project(&overlay, &payload, &direct).unwrap_err(),
    );
    assert_eq!(error.code(), FeeRejectionCode::AuthorityPayerInsufficient);
    payload.fee_payment = intent(Quantity::one());
    let error = crate::execution_attempt::expect_completed_rejection(
        project(&overlay, &payload, &direct).unwrap_err(),
    );
    assert_eq!(error.code(), FeeRejectionCode::SignedLimitExceeded);
    // Pipeline asset resolution precedes the Nexus cap and custody checks.
    let error = crate::execution_attempt::expect_completed_rejection(
        project(&overlay, &payload, &pipeline).unwrap_err(),
    );
    assert_eq!(error.code(), FeeRejectionCode::InvalidFeeIntent);
    drop(overlay);
    let gas_asset =
        AssetDefinitionId::parse_address_literal(&pipeline.gas.accepted_assets[0]).unwrap();
    payload.fee_payment = FeePaymentIntent::authority(
        vec![
            FeeChargeLimit::new(FeeChargeKind::Nexus, asset, nexus.fees.base_fee.clone()),
            FeeChargeLimit::new(
                FeeChargeKind::PipelineGas,
                gas_asset,
                Quantity::from(1_000_000_u32),
            ),
        ],
        None,
    );
    let complete = project(&world.block(), &payload, &pipeline)
        .unwrap()
        .expect("gas tail still needs a quote");
    assert_eq!(complete.charges.len(), 2);
    assert_eq!(
        complete.authority_balances[&payer],
        Quantity::from(1_000_000_u32)
    );
}

#[test]
fn transfer_admission_checks_limits_and_balance_without_a_gas_tail() {
    let (world, nexus, mut pipeline, mut payload) = multi_component_fee_quote_fixture();
    pipeline.gas.accepted_assets.clear();
    let asset = nexus.fees.fee_asset_id.clone();
    let payer = AssetId::new(asset.clone(), payload.authority.clone());
    payload.instructions = vec![InstructionBox::from(Transfer::asset_quantity(
        payer.clone(),
        1_u32,
        BOB_ID.clone(),
    ))]
    .into();
    let witness = iroha_test_samples::sample_account_witness(&payload.authority);
    let evaluate = |payload: &TransactionPayload| {
        evaluate_nexus_fee_admission_payload(
            &world.view(),
            &nexus,
            &nexus.fees,
            &pipeline,
            &crate::gas::DEFAULT_ZK_GAS,
            FeeQuoteSubject::Draft {
                payload,
                witness: &witness,
            },
            0,
            1,
            Some(DataSpaceId::UNIVERSAL),
            true,
        )
        .map(ValidatedFeeAdmission::into_rejection_tail_quote)
    };
    let error =
        crate::execution_attempt::expect_completed_rejection(evaluate(&payload).unwrap_err());
    assert_eq!(error.code(), FeeRejectionCode::InvalidFeeIntent);
    payload.fee_payment = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            asset,
            nexus.fees.base_fee.clone(),
        )],
        None,
    );
    assert_eq!(evaluate(&payload).unwrap(), None);
    let quote = quote_nexus_fee_admission_payload(
        &world.view(),
        &nexus,
        &pipeline,
        &crate::gas::DEFAULT_ZK_GAS,
        &payload,
        &witness,
        0,
        None,
        1,
        Some(DataSpaceId::UNIVERSAL),
    )
    .unwrap();
    assert_eq!(
        quote.authority_balances[&payer],
        Quantity::from(1_000_000_u32)
    );
    assert_eq!(quote.authority_charge_assets[&FeeChargeKind::Nexus], payer);
}

#[test]
fn direct_fee_admission_borrows_the_live_balance_until_export() {
    let (world, nexus, mut pipeline, payload) = multi_component_fee_quote_fixture();
    pipeline.gas.accepted_assets.clear();
    let payer = AssetId::new(nexus.fees.fee_asset_id.clone(), payload.authority.clone());
    let witness = iroha_test_samples::sample_account_witness(&payload.authority);
    let evaluate = |world: &crate::state::WorldBlock<'_>, reserved: bool| {
        let admission = evaluate_nexus_fee_admission_payload(
            world,
            &nexus,
            &nexus.fees,
            &pipeline,
            &crate::gas::DEFAULT_ZK_GAS,
            FeeQuoteSubject::Draft {
                payload: &payload,
                witness: &witness,
            },
            0,
            1,
            Some(DataSpaceId::UNIVERSAL),
            false,
        )
        .unwrap();
        let [bucket] = admission.authority_buckets.as_slice() else {
            panic!("one direct fee balance");
        };
        assert_eq!(bucket.asset, payer);
        match &bucket.amount {
            Cow::Borrowed(live) => {
                assert!(!reserved);
                assert!(std::ptr::eq(
                    *live,
                    world.assets().get(&payer).unwrap().as_ref()
                ));
            }
            Cow::Owned(_) => assert!(reserved),
        }
        admission.into_quote()
    };
    let mut overlay = world.block();
    let original = evaluate(&overlay, false);
    overlay
        .public_lane_stake_reserves
        .insert(payer.clone(), "999997.5".parse().unwrap());
    let reduced = evaluate(&overlay, true);
    assert_eq!(
        reduced.authority_balances[&payer],
        "2.5".parse::<Quantity>().unwrap()
    );
    assert_eq!(
        original.authority_balances[&payer],
        Quantity::from(1_000_000_u32)
    );
    drop(overlay);
    assert_eq!(evaluate(&world.block(), false), original);
}

#[test]
fn admission_aggregates_shared_gas_and_nexus_funding_before_checking_balances() {
    let (world, mut nexus, mut pipeline, payload) = multi_component_fee_quote_fixture();
    let asset = nexus.fees.fee_asset_id.clone();
    pipeline.gas.accepted_assets = vec![asset.canonical_address()];
    pipeline.gas.units_per_gas[0].asset = asset.canonical_address();
    let witness = iroha_test_samples::sample_account_witness(&payload.authority);
    let mut world = world.block();
    let evaluate = |world: &crate::state::WorldBlock<'_>,
                    nexus: &iroha_config::parameters::actual::Nexus| {
        evaluate_nexus_fee_admission_payload(
            world,
            nexus,
            &nexus.fees,
            &pipeline,
            &crate::gas::DEFAULT_ZK_GAS,
            FeeQuoteSubject::Draft {
                payload: &payload,
                witness: &witness,
            },
            0,
            1,
            Some(DataSpaceId::UNIVERSAL),
            false,
        )
        .map(ValidatedFeeAdmission::into_rejection_tail_quote)
    };
    let quote = evaluate(&world, &nexus)
        .unwrap()
        .expect("pipeline gas tail");
    let payer = AssetId::new(asset, payload.authority.clone());
    assert_eq!(quote.charges.len(), 2);
    assert_eq!(quote.authority_balances.len(), 1);
    assert_eq!(
        quote.authority_balances[&payer],
        Quantity::from(1_000_000_u32)
    );
    for kind in [FeeChargeKind::Nexus, FeeChargeKind::PipelineGas] {
        assert_eq!(quote.authority_charge_assets[&kind], payer);
    }
    // Leave exactly enough for both charges. The shared reserve must be
    // subtracted once, both in admission and in the exported queue capacity.
    let total = quote.charges[0]
        .max_bound
        .checked_add(&quote.charges[1].max_bound)
        .unwrap();
    let reserved = quote.authority_balances[&payer]
        .checked_sub(&total)
        .unwrap();
    world
        .public_lane_stake_reserves
        .insert(payer.clone(), reserved.clone());
    let exact = evaluate(&world, &nexus)
        .unwrap()
        .expect("both charges funded");
    assert_eq!(exact.authority_balances[&payer], total);
    world.public_lane_stake_reserves.insert(
        payer.clone(),
        reserved.checked_add(&Quantity::one()).unwrap(),
    );
    let error =
        crate::execution_attempt::expect_completed_rejection(evaluate(&world, &nexus).unwrap_err());
    assert_eq!(error.code(), FeeRejectionCode::AuthorityPayerInsufficient);
    world.public_lane_stake_reserves.remove(payer.clone());

    // The payer can fund either component alone, but cannot fund both.
    nexus.fees.base_fee = Quantity::from(1_000_000_u32);
    let error =
        crate::execution_attempt::expect_completed_rejection(evaluate(&world, &nexus).unwrap_err());
    assert_eq!(error.code(), FeeRejectionCode::AuthorityPayerInsufficient);
    let required = nexus
        .fees
        .base_fee
        .checked_add(&quote.charges[1].max_bound)
        .unwrap();
    assert!(
        error
            .reason()
            .contains(&format!("requires {required}, available 1000000"))
    );
}

#[test]
fn authority_fee_limits_keep_reserved_xor_out_of_distinct_asset_capacity() {
    let (world, nexus, pipeline, mut payload) = multi_component_fee_quote_fixture();
    let witness = iroha_test_samples::sample_account_witness(&payload.authority);
    let mut world = world.block();
    let xor = AssetId::new(nexus.fees.fee_asset_id.clone(), payload.authority.clone());
    // This component fixture has 1,000,000 of each asset and a two-XOR base fee.
    // Leave exactly one fee available for the queue across all reservations.
    world
        .public_lane_stake_reserves
        .insert(xor.clone(), 999_998_u32.into());
    let draft = quote_nexus_fee_admission_draft(
        &world,
        &nexus,
        &pipeline,
        &crate::gas::DEFAULT_ZK_GAS,
        &payload,
        &witness,
        0,
        None,
        1,
        Some(DataSpaceId::UNIVERSAL),
    )
    .unwrap();
    let gas = &draft.quote.authority_charge_assets[&FeeChargeKind::PipelineGas];
    assert_ne!(gas.definition(), xor.definition());
    assert_eq!(draft.quote.authority_balances[&xor], Quantity::from(2_u32));
    assert_eq!(
        draft.quote.authority_balances[gas],
        Quantity::from(1_000_000_u32)
    );

    let strict = |world: &crate::state::WorldBlock<'_>, payload: &TransactionPayload| {
        quote_nexus_fee_admission_payload(
            world,
            &nexus,
            &pipeline,
            &crate::gas::DEFAULT_ZK_GAS,
            payload,
            &witness,
            0,
            None,
            1,
            Some(DataSpaceId::UNIVERSAL),
        )
    };
    payload.fee_payment = draft.recommended_intent;
    assert_eq!(strict(&world, &payload).unwrap(), draft.quote);
    for index in 0..2 {
        let mut changed = payload.clone();
        let mut limits = changed.fee_payment.charge_limits().to_vec();
        limits[index].max_amount = limits[index]
            .max_amount
            .checked_sub(&Quantity::one())
            .unwrap();
        changed.fee_payment = FeePaymentIntent::authority(limits, None);
        let error = crate::execution_attempt::expect_completed_rejection(
            strict(&world, &changed).unwrap_err(),
        );
        assert_eq!(error.code(), FeeRejectionCode::SignedLimitExceeded);

        // An adequate amount in the other asset cannot authorize this charge.
        let mut limits = payload.fee_payment.charge_limits().to_vec();
        limits[index].asset_definition_id = limits[1 - index].asset_definition_id.clone();
        changed.fee_payment = FeePaymentIntent::authority(limits, None);
        let error = crate::execution_attempt::expect_completed_rejection(
            strict(&world, &changed).unwrap_err(),
        );
        assert_eq!(error.code(), FeeRejectionCode::FeeAssetNotCovered);
    }
    world
        .public_lane_stake_reserves
        .insert(xor, 999_999_u32.into());
    let error =
        crate::execution_attempt::expect_completed_rejection(strict(&world, &payload).unwrap_err());
    assert_eq!(error.code(), FeeRejectionCode::AuthorityPayerInsufficient);
}

#[test]
fn fee_bound_meters_empty_and_instruction_only_batches() {
    let witness = AuthorityWitness::try_from_key(ALICE_KEYPAIR.public_key()).unwrap();
    let gas = &crate::gas::DEFAULT_ZK_GAS;
    for instructions in [
        Vec::new(),
        vec![
            InstructionBox::from(Log::new(Level::INFO, "first".to_owned())),
            InstructionBox::from(Log::new(Level::INFO, "second".to_owned())),
        ],
    ] {
        let count = instructions.len();
        let expected_gas = isi_gas::meter_instructions(&instructions, gas).unwrap();
        let items = instructions
            .into_iter()
            .map(ExecutableBatchItem::Instruction)
            .collect::<Vec<_>>();
        let payload = TransactionBuilder::new(
            executor_test_network_id(b"batch-fee"),
            ALICE_ID.clone(),
            FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_executable(Executable::Batch(items.into()))
        .into_payload()
        .unwrap();
        let subject = FeeQuoteSubject::Draft {
            payload: &payload,
            witness: &witness,
        };
        assert_eq!(
            fee_bound_for_admission_payload(subject, gas).unwrap(),
            (subject.metered_bytes().unwrap(), count, expected_gas)
        );
    }
}

#[test]
fn fee_bound_for_mixed_batch_counts_direct_instructions_and_requires_signed_limit() {
    let network = executor_test_network_id(b"mixed-batch-fee");
    let call = ContractInvocation {
        contract_address: ContractAddress::derive(&network, &ALICE_ID, 31, DataSpaceId::UNIVERSAL)
            .unwrap(),
        expected_code_hash: Hash::new(b"mixed-batch-fee"),
        entrypoint: "main".to_owned(),
        arguments: None,
    };
    let items = vec![
        ExecutableBatchItem::Instruction(Log::new(Level::INFO, "first".to_owned()).into()),
        ExecutableBatchItem::ContractCall(call),
        ExecutableBatchItem::Instruction(Log::new(Level::INFO, "second".to_owned()).into()),
    ];
    let limit = nonzero!(9_876_u64);
    let mut payload = TransactionBuilder::new(
        network,
        ALICE_ID.clone(),
        FeePaymentIntent::authority(Vec::new(), Some(limit)),
    )
    .with_executable(Executable::Batch(items.into()))
    .into_payload()
    .unwrap();
    let witness = AuthorityWitness::try_from_key(ALICE_KEYPAIR.public_key()).unwrap();
    let bound = |payload: &TransactionPayload| {
        fee_bound_for_admission_payload(
            FeeQuoteSubject::Draft {
                payload,
                witness: &witness,
            },
            &crate::gas::DEFAULT_ZK_GAS,
        )
    };
    assert_eq!(
        bound(&payload).unwrap(),
        (
            fee_metered_draft_bytes(&payload, &witness).unwrap(),
            2,
            limit.get()
        )
    );
    payload.fee_payment = FeePaymentIntent::authority(Vec::new(), None);
    let error = crate::execution_attempt::expect_completed_rejection(bound(&payload).unwrap_err());
    assert_eq!(error.code(), FeeRejectionCode::InvalidGasLimit);
    assert_eq!(error.reason(), "missing gas limit in fee payment intent");
}

/// The proof uses the committed ZK gas schedule. Both quotes also charge the
/// authority's first controller write independently of the proof schedule.
#[test]
fn fee_quote_prices_a_proof_instruction_with_the_committed_gas_schedule() {
    use iroha_data_model::{
        isi::zk::VerifyProof,
        parameter::Parameter,
        proof::{ProofAttachment, VerifyingKeyId},
        zk_validity_policy::ZkValidityPolicyV1,
    };
    let (world, nexus, pipeline, log_payload) = multi_component_fee_quote_fixture();
    let mut policy = ZkValidityPolicyV1::protocol_default();
    policy.gas.proof_base += 19;
    policy.gas.per_proof_byte += 2;
    policy
        .validate()
        .expect("a policy that differs in gas is valid");
    {
        let mut parameters = crate::state::parameter_cell_block_for_testing(&world).unwrap();
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            Parameter::Custom(policy.clone().into_custom_parameter()),
            world.sccp_committee_generations.allocation_budget(),
        )
        .expect("valid fixture parameters");
        parameters.commit();
    }
    let fixture = crate::zk::test_utils::native_framing_fixture_envelope(
        crate::zk::confidential_v2::CONFIDENTIAL_TRANSFER_V2_CIRCUIT_ID,
        [0u8; 32],
    );
    let proof_box = fixture.proof_box("pipa-r/pasta");
    let attachment = ProofAttachment::new_ref(
        proof_box.backend.clone(),
        proof_box,
        VerifyingKeyId::new("pipa-r/pasta", "vk-fee-quote"),
    );
    let proof_bytes = attachment.proof.bytes.len() as u64;
    let delta = 19 + 2 * proof_bytes;
    let payload = TransactionBuilder::new(
        executor_test_network_id(b"fee-quote"),
        log_payload.authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([VerifyProof::new(attachment)])
    .into_payload()
    .expect("canonical unsigned payload");

    let mut state = crate::state::State::new_for_testing(
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    // A node that installed another schedule: the view must not expose it.
    let mut divergent = crate::state::default_zk_config();
    divergent.gas.proof_base = 1;
    divergent.gas.per_proof_byte = 1_000;
    state
        .install_node_zk(divergent)
        .expect("node ZK resources install");
    let view = state.view();
    let committed = view.zk.gas;
    assert_eq!(committed.proof_base, policy.gas.proof_base);
    assert_eq!(committed.per_proof_byte, policy.gas.per_proof_byte);

    // The fee bound meters the instructions with the schedule it is given.
    let witness = iroha_test_samples::sample_account_witness(&payload.authority);
    let draft = || FeeQuoteSubject::Draft {
        payload: &payload,
        witness: &witness,
    };
    let (_, count, gas_committed) =
        fee_bound_for_admission_payload(draft(), &committed).expect("bound under the policy");
    let (_, _, gas_default) = fee_bound_for_admission_payload(draft(), &crate::gas::DEFAULT_ZK_GAS)
        .expect("bound under the default");
    assert_eq!(count, 1);
    assert_eq!(gas_committed - gas_default, delta);

    // The authority has no record yet. Price its first write from the original
    // key independently of the quote's controller-record simulation (§7.1).
    assert!(
        view.world()
            .account_controller(&payload.authority)
            .is_none()
    );
    let controller = iroha_data_model::account::AccountController::single(
        iroha_test_samples::sample_account_key(&payload.authority).expect("fixture authority key"),
    );
    let record_gas = crate::gas::account_controller_record_gas(&controller);
    assert!(record_gas > 0);
    let pipeline_gas_bound = |zk_gas: &ConfidentialGas| {
        let draft = quote_nexus_fee_admission_draft(
            view.world(),
            &nexus,
            &pipeline,
            zk_gas,
            &payload,
            &witness,
            0,
            crate::smartcontracts::isi::sccp::hold::committed_time_ms(&view)
                .expect("original committed fixture clock"),
            1,
            Some(DataSpaceId::UNIVERSAL),
        )
        .expect("draft quote");
        draft
            .quote
            .charges
            .iter()
            .find(|charge| charge.kind == FeeChargeKind::PipelineGas)
            .expect("the fixture charges pipeline gas")
            .max_bound
            .clone()
    };
    // The fixture charges three units per gas unit. Only proof gas changes.
    let policy_bound = pipeline_gas_bound(&committed);
    let default_bound = pipeline_gas_bound(&crate::gas::DEFAULT_ZK_GAS);
    assert_eq!(
        policy_bound,
        Quantity::from(u128::from(gas_committed + record_gas) * 3)
    );
    assert_eq!(
        default_bound,
        Quantity::from(u128::from(gas_default + record_gas) * 3)
    );
    assert_eq!(
        policy_bound.checked_sub(&default_bound).unwrap(),
        Quantity::from(u128::from(delta) * 3)
    );
}
/// A quote and the execution of the transaction it prices bill the same bytes, for a single-key
/// and a multisig authority alike: the draft quote bills the data model's
/// `fee_metered_draft_bytes` of the payload and the witness the signer attaches, and every
/// execution billing site (settlement, the execution fee meter, the Nexus fee receipt check) its
/// `fee_metered_bytes`, the one owner of the basis: the payload's canonical frame length plus the
/// witness's bare encoding. Neither the primary signature nor the multisig bundle is billed
/// (`specs/account_id_commitment.md` section 5.8).
#[test]
fn fee_quote_and_execution_bill_the_same_bytes_for_single_key_and_multisig_transactions() {
    let network = executor_test_network_id(b"fee-metered-bytes");
    let builder = |authority: AccountId| {
        TransactionBuilder::new(
            network,
            authority,
            iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
        )
        .with_instructions([Log::new(Level::INFO, "metered".to_owned())])
    };
    let assert_parity = |signed: &SignedTransaction, witness: &AuthorityWitness| {
        let payload_frame = norito::canonical_frame_len(signed.payload()).expect("payload frame");
        // Execution: settlement, the fee meter and the receipt check bill this.
        let metered = fee_metered_bytes(signed).expect("metered bytes");
        assert_eq!(
            metered,
            payload_frame + norito::codec::encode_adaptive(witness).len(),
            "only the bare witness value is added to the payload frame"
        );
        // Quote of the unsigned draft with the witness its signer attaches.
        assert_eq!(
            fee_metered_draft_bytes(signed.payload(), witness).expect("draft bytes"),
            metered
        );
        let draft = || FeeQuoteSubject::Draft {
            payload: signed.payload(),
            witness,
        };
        assert_eq!(
            FeeQuoteSubject::Signed(signed)
                .metered_bytes()
                .expect("signed subject"),
            metered
        );
        assert_eq!(draft().metered_bytes().expect("draft subject"), metered);
        let input = ExecutionFeeInput::new(signed);
        assert_eq!(input.metered_bytes().unwrap(), metered);
        assert_eq!(input.bytes.get(), None, "non-transfer source");
        let signed_bound = fee_bound_for_admission_payload(
            FeeQuoteSubject::Signed(signed),
            &crate::gas::DEFAULT_ZK_GAS,
        )
        .expect("signed fee bound");
        assert_eq!(signed_bound.0, metered);
        assert_eq!(
            signed_bound,
            fee_bound_for_admission_payload(draft(), &crate::gas::DEFAULT_ZK_GAS)
                .expect("draft fee bound")
        );
        assert!(metered < norito::canonical_frame_len(signed).expect("envelope frame"));
    };

    let single = checked_keypair_with_algorithm(Algorithm::Ed25519);
    let single_tx = builder(AccountId::new(single.public_key().clone())).sign(single.private_key());
    assert!(single_tx.multisig_signatures().is_none());
    let single_witness = AuthorityWitness::try_from_key(single.public_key()).expect("key witness");
    assert_parity(&single_tx, &single_witness);

    let first = checked_keypair_with_algorithm(Algorithm::Ed25519);
    let second = checked_keypair_with_algorithm(Algorithm::Ed25519);
    let policy = iroha_data_model::account::MultisigPolicy::new(
        2,
        vec![
            iroha_data_model::account::MultisigMember::new(first.public_key().clone(), 1)
                .expect("first member"),
            iroha_data_model::account::MultisigMember::new(second.public_key().clone(), 1)
                .expect("second member"),
        ],
    )
    .expect("2-of-2 policy");
    let multisig = builder(AccountId::new_multisig(policy.clone()));
    let one = multisig
        .clone()
        .sign_multisig_with_policy(&policy, [first.private_key()]);
    let both =
        multisig.sign_multisig_with_policy(&policy, [first.private_key(), second.private_key()]);
    assert_eq!(one.payload(), both.payload());
    let policy_witness = AuthorityWitness::try_from_controller(
        &iroha_data_model::account::AccountController::Multisig(policy.clone()),
    )
    .expect("policy witness");
    assert_parity(&one, &policy_witness);
    assert_parity(&both, &policy_witness);
    // The bundle is not billed: two member signatures meter the bytes of one.
    assert_eq!(
        fee_metered_bytes(&one).expect("one signature"),
        fee_metered_bytes(&both).expect("two signatures")
    );
    assert!(
        norito::canonical_frame_len(&one).expect("one-signature envelope")
            < norito::canonical_frame_len(&both).expect("two-signature envelope")
    );
}

#[test]
fn transfer_controller_quote_charges_only_the_live_authority_write() {
    use iroha_data_model::account::AccountController;

    let (mut world, nexus, _, _) = multi_component_fee_quote_fixture();
    let signer = checked_keypair_with_algorithm(Algorithm::Ed25519);
    let controller = AccountController::single(signer.public_key().clone());
    let authority = controller.account_id().unwrap();
    let network = executor_test_network_id(b"transfer-controller-quote");
    let rows = [InstructionBox::from(Transfer::asset_quantity(
        AssetId::new(nexus.fees.fee_asset_id, authority.clone()),
        1_u32,
        BOB_ID.clone(),
    ))];
    let transaction = TransactionBuilder::new(
        network,
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions(rows.clone())
    .sign(signer.private_key());
    let input = ExecutionFeeInput::new(&transaction);
    let write = crate::gas::account_controller_record_gas(&controller);
    assert!(write > 0);
    for expected in [write, 0] {
        let view = world.view();
        assert_eq!(
            controller_record::simulate_for_testing(&view, &authority, 0, network, &rows),
            (0, 0),
        );
        for subject in [
            FeeQuoteSubject::Signed(&transaction),
            FeeQuoteSubject::Execution(&input),
        ] {
            assert_eq!(
                controller_record::quoted_controller_record_gas(&view, subject, 0).unwrap(),
                expected,
            );
        }
        drop(view);
        if expected == write {
            world.record_account_controllers_for_tests([controller.clone()]);
        }
    }
}

#[test]
fn transfer_quote_reuses_its_own_measurement_and_keeps_bounded_charges() {
    let signer = checked_keypair_with_algorithm(Algorithm::Ed25519);
    let authority = AccountId::new(signer.public_key().clone());
    let definition = AssetDefinitionId::derive_from_components(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "rose".parse().unwrap(),
    );
    let transaction = TransactionBuilder::new(
        executor_test_network_id(b"transfer-fee-basis"),
        authority.clone(),
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Transfer::asset_quantity(
        AssetId::new(definition, authority),
        1_u32,
        checked_account_id(),
    )])
    .sign(signer.private_key());
    let input = ExecutionFeeInput::new(&transaction);
    assert!(std::ptr::eq(input.transaction(), &transaction));
    let quote = FeeQuoteSubject::Execution(&input);
    assert_eq!(input.bytes.get(), None);
    let bytes = quote.metered_bytes().unwrap();
    let recorded = input.bytes.get().unwrap();
    assert_eq!(recorded.1, bytes);
    // Model a different registry binding without replacing the shared registry.
    input.bytes.set(Some(("different-transfer-id", usize::MAX)));
    assert_eq!(quote.metered_bytes().unwrap(), bytes);
    assert_eq!(input.bytes.get(), Some(recorded));
    assert!(std::ptr::eq(quote.payload(), transaction.payload()));
    assert_eq!(
        quote.metered_bytes().unwrap(),
        fee_metered_bytes(&transaction).unwrap()
    );
    assert_eq!(
        fee_bound_for_admission_payload(quote, &crate::gas::DEFAULT_ZK_GAS)
            .unwrap()
            .0,
        bytes
    );
    norito::core::with_decode_limits_scope(norito::canonical_decode_limits(4096), || {
        let bounded = ExecutionFeeInput::new(&transaction);
        assert_eq!(bounded.metered_bytes().unwrap(), bytes);
        assert_eq!(bounded.bytes.get(), None);
    });
    let limits = norito::core::EncodeWorkLimits {
        max_frame_bytes: 4096,
        max_byte_visits: 0,
        max_operations: 0,
        max_depth: 64,
    };
    assert!(matches!(
        norito::core::with_bounded_encode_work(limits, || quote.metered_bytes()),
        Err(norito::core::BoundedEncodeWorkError::Refused(_))
    ));
    let retry = ExecutionFeeInput::new(&transaction);
    assert_eq!(retry.bytes.get(), None);
    assert!(matches!(
        norito::core::with_bounded_encode_work(limits, || retry.metered_bytes()),
        Err(norito::core::BoundedEncodeWorkError::Refused(_))
    ));
    assert_eq!(retry.bytes.get(), None);
    assert_eq!(retry.metered_bytes().unwrap(), bytes);
    assert_eq!(retry.bytes.get(), Some(recorded));
}
