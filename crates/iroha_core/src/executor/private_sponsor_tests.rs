//! Native child sponsorship end to end from program creation through the signed burn.
use super::*;
use iroha_data_model::{
    isi::{Log, nexus::*},
    nexus::{
        FeeSponsorAssetBudget, FeeSponsorBeneficiaryLimit, FeeSponsorNativeInstructionSelector,
        FeeSponsorPrivatePaymentSelector, FeeSponsorProgram, FeeSponsorRule,
    },
    transaction::TransactionBuilder,
};
use iroha_test_samples::{ALICE_ID, BOB_ID, BOB_KEYPAIR, CARPENTER_ID};

#[test]
fn private_fee_sponsor_quotes_reserves_charges_and_revokes_local_funds() {
    let (state, ds, currency) = root_fees::private_sponsor_fixture();
    let program = FeeSponsorProgramId::new(ALICE_ID.clone(), "local".parse().unwrap());
    let budget = FeeSponsorAssetBudget {
        asset_definition_id: currency.clone(),
        per_transaction: 400u32.into(),
        per_block: 450u32.into(),
        per_program_epoch: 480u32.into(),
        per_beneficiary_epoch: 450u32.into(),
        reserve_floor: 20u32.into(),
        epoch_length_blocks: 5u64.try_into().unwrap(),
    };
    let revision = FeeSponsorProgramRevision {
        program_id: program.clone(),
        revision: 1,
        eligibility: FeeSponsorEligibility::EnrolledOnly,
        rules: vec![FeeSponsorRule {
            id: "messages".parse().unwrap(),
            effect: FeeSponsorRuleEffect::Allow,
            selectors: vec![
                FeeSponsorRuleSelector::NativeInstruction(FeeSponsorNativeInstructionSelector {
                    wire_id: "iroha.log".into(),
                    asset_definition_id: None,
                }),
                FeeSponsorRuleSelector::BeneficiaryLimit(FeeSponsorBeneficiaryLimit {
                    beneficiary: BOB_ID.clone(),
                    per_epoch: 400u32.into(),
                }),
            ],
        }],
        asset_budgets: vec![budget],
    };
    let stage: InstructionBox = StageFeeSponsorProgramRevision {
        revision: revision.clone(),
    }
    .into();
    let baseline = &crate::runtime::release_catalog().unwrap().baseline;
    assert!(crate::runtime::envelope::refuse_unexecutable_envelope(baseline, 2, &stage).is_err());
    assert!(
        crate::runtime::envelope::refuse_unexecutable_envelope(
            state.world_view().runtime_selection(),
            2,
            &stage
        )
        .is_ok()
    );
    let setup: [InstructionBox; 5] = [
        CreateFeeSponsorProgram {
            program: FeeSponsorProgram::new(program.clone(), ALICE_ID.clone()),
        }
        .into(),
        stage,
        FundFeeSponsorProgram {
            program_id: program.clone(),
            asset_definition_id: currency.clone(),
            amount: 500u32.into(),
        }
        .into(),
        EnrollFeeSponsorBeneficiary {
            program_id: program.clone(),
            beneficiary: BOB_ID.clone(),
        }
        .into(),
        ActivateFeeSponsorProgramRevision {
            program_id: program.clone(),
            revision: 1,
            activate_at_height: 2,
        }
        .into(),
    ];
    let network = *state.view().network_id();
    let build = |intent| {
        TransactionBuilder::new(network, BOB_ID.clone(), intent)
            .with_instructions([Log::new(iroha_logger::Level::INFO, "local".into())])
            .sign(BOB_KEYPAIR.private_key())
    };
    let draft = build(FeePaymentIntent::sponsor(program.clone(), 1, vec![], None));
    let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"private program setup"));
    tx.current_dataspace_id = Some(ds);
    tx.world.current_dataspace_id = Some(ds);
    tx.world
        .record_account_controller(
            &BOB_ID,
            &iroha_data_model::account::AccountController::single(BOB_KEYPAIR.public_key().clone()),
        )
        .unwrap();
    for isi in setup {
        root_scope::ensure_instruction_scope(&isi, &ALICE_ID, &mut tx).unwrap();
        isi.execute(&ALICE_ID, &mut tx).unwrap();
    }
    tx.apply();
    let mut nexus = block.nexus.clone();
    nexus
        .dataspace_fee_sponsor_program_ids
        .insert(ds, program.clone());
    let quote = |tx: &StateTransaction<'_, '_>, route| {
        quote_nexus_fee_admission_draft(
            &tx.world,
            &nexus,
            &Pipeline::default(),
            &crate::gas::DEFAULT_ZK_GAS,
            draft.payload(),
            &AuthorityWitness::try_from_key(BOB_KEYPAIR.public_key()).unwrap(),
            0,
            None,
            2,
            Some(route),
        )
    };
    for (window, code) in [
        (
            FeeSponsorBudgetWindow::Block(FeeSponsorBlockBudgetWindow { height: 2 }),
            FeeRejectionCode::ProgramBlockBudgetExhausted,
        ),
        (
            FeeSponsorBudgetWindow::ProgramEpoch(FeeSponsorProgramEpochBudgetWindow { epoch: 0 }),
            FeeRejectionCode::ProgramEpochBudgetExhausted,
        ),
        (
            FeeSponsorBudgetWindow::BeneficiaryEpoch(FeeSponsorBeneficiaryEpochBudgetWindow {
                epoch: 0,
                beneficiary: BOB_ID.clone(),
            }),
            FeeRejectionCode::BeneficiaryEpochBudgetExhausted,
        ),
    ] {
        let mut attempt = block.transaction();
        let key = FeeSponsorBudgetCounterKey {
            program_id: program.clone(),
            asset_definition_id: currency.clone(),
            window,
        };
        Executor::increment_fee_sponsor_counter(&mut attempt, key, &Quantity::from(440u32))
            .unwrap();
        assert_eq!(
            crate::execution_attempt::expect_completed_rejection(quote(&attempt, ds).unwrap_err())
                .code(),
            code
        );
    }
    let tx = block.transaction();
    assert!(quote(&tx, DataSpaceId::UNIVERSAL).is_err());
    assert_eq!(
        effective_private_fee_sponsor_revision(&tx.world, &program, 2).unwrap(),
        1
    );
    assert!(effective_private_fee_sponsor_revision(&tx.world, &program, 1).is_err());
    let request = QueryRequest::Singular(SingularQueryBox::FindFeeSponsorProgramById(
        iroha_data_model::query::nexus::prelude::FindFeeSponsorProgramById {
            id: program.clone(),
        },
    ));
    for (reader, allowed) in [
        (&*ALICE_ID, true),
        (&*BOB_ID, true),
        (&*CARPENTER_ID, false),
    ] {
        assert_eq!(
            validate_builtin_native_query_permission(&tx.world, reader, &request, 1).is_ok(),
            allowed
        );
    }
    let approved = quote(&tx, ds).unwrap();
    assert_eq!(
        approved.quote.capacities[&currency].beneficiary_epoch_remaining,
        Quantity::from(400u32)
    );
    assert_eq!(
        approved.quote.debit_source,
        FeeDebitSource::SponsorProgram(program.clone())
    );
    assert_eq!(approved.quote.program_revision, Some(1));
    assert!(approved.quote.relay_leases.is_empty());
    assert!(approved.quote.authority_balances.is_empty());
    assert_eq!(approved.quote.charges[0].asset_definition_id, currency);
    // One Log costs 8 + 5 gas. Bob's recorded controller incurs no write.
    assert_eq!(approved.quote.charges[0].max_bound, Quantity::from(57u32));
    crate::queue::check_private_sponsor_reservation(&tx.world, &BOB_ID, ds, approved.quote);
    let signed = build(approved.recommended_intent);
    crate::queue::check_private_sponsor_hold_outlives_its_window(
        &tx.world,
        &nexus,
        ds,
        signed.clone(),
    );
    let asset = |owner: &AccountId| {
        AssetId::with_scope(
            currency.clone(),
            owner.clone(),
            AssetBalanceScope::Dataspace(ds),
        )
    };
    assert!(
        check_private_fee_payer(
            &tx.world,
            tx.world.parameters().root_fees().unwrap(),
            &CARPENTER_ID,
            &FeePaymentIntent::authority(Vec::new(), None),
            2
        )
        .is_err()
    );
    let extra = FeePaymentIntent::sponsor(
        program.clone(),
        1,
        vec![FeeChargeLimit::new(
            FeeChargeKind::PipelineGas,
            currency.clone(),
            Quantity::one(),
        )],
        None,
    );
    assert!(
        check_private_fee_payer(
            &tx.world,
            tx.world.parameters().root_fees().unwrap(),
            &BOB_ID,
            &extra,
            2
        )
        .is_err()
    );
    drop(tx);
    let bind = |tx: &mut StateTransaction<'_, '_>| {
        tx.tx_call_hash = Some(Hash::from(signed.hash_as_entrypoint()));
        tx.current_dataspace_id = Some(ds);
        tx.world.current_dataspace_id = Some(ds);
        tx.current_lane_id = Some(iroha_model_base::topology::LaneId::SINGLE);
        tx.current_entrypoint_index = Some(0);
        tx.current_network_entrypoint_hash = Some(signed.hash_as_entrypoint());
        tx.current_tx_hash = Some(signed.hash());
    };
    let hash = Hash::from(signed.hash_as_entrypoint());
    let mut tx = block.transaction_for_fastpq_testing(hash);
    bind(&mut tx);
    let previous = FeeSponsorBudgetCounterKey {
        program_id: program.clone(),
        asset_definition_id: currency.clone(),
        window: FeeSponsorBudgetWindow::Block(FeeSponsorBlockBudgetWindow { height: 1 }),
    };
    Executor::increment_fee_sponsor_counter(&mut tx, previous.clone(), &Quantity::from(440u32))
        .unwrap();
    let bytes = fee_metered_bytes(&signed).unwrap();
    Executor::charge_nexus_fees(&mut tx, &BOB_ID, &signed, Some(&program), bytes, 1, 13).unwrap();
    assert!(
        tx.world
            .fee_sponsor_budget_counters()
            .get(&previous)
            .is_none()
    );
    let receipt = tx.pending_nexus_fee_receipt.as_ref().unwrap();
    let original = iroha_data_model::transaction::TransactionEntrypoint::External(signed.clone());
    receipt.validate_for_network_input(&original, 2).unwrap();
    let mut drift = receipt.clone();
    drift.program_revision = Some(2);
    assert!(drift.validate_for_network_input(&original, 2).is_err());
    assert_eq!(receipt.dataspace_id, ds);
    assert_eq!(receipt.fee_amount, Quantity::from(57u32));
    assert_eq!(receipt.program_revision, Some(1));
    assert_eq!(
        receipt.debit_source,
        FeeDebitSource::SponsorProgram(program.clone())
    );
    assert_eq!(
        tx.world
            .assets()
            .get(&asset(&CARPENTER_ID))
            .unwrap()
            .as_ref(),
        &Quantity::from(443u32)
    );
    assert_eq!(
        tx.world.assets().get(&asset(&ALICE_ID)).unwrap().as_ref(),
        &Quantity::from(500u32)
    );
    assert!(tx.world.assets().get(&asset(&BOB_ID)).is_none());
    assert!(
        tx.world
            .assets()
            .get(&AssetId::of(currency.clone(), CARPENTER_ID.clone()))
            .is_none()
    );
    assert_eq!(
        tx.world
            .asset_definition(&currency)
            .unwrap()
            .total_quantity(),
        &Quantity::from(943u32)
    );
    let vault = FeeSponsorVaultKey {
        program_id: program.clone(),
        asset_definition_id: currency.clone(),
    };
    assert_eq!(
        tx.world.fee_sponsor_vaults().get(&vault).unwrap().balance,
        Quantity::from(443u32)
    );
    assert_eq!(tx.world.fee_sponsor_budget_counters().iter().count(), 3);
    crate::runtime::catalog::private_sponsorship::check_snapshot(&*tx.world).unwrap();
    assert!(
        tx.world
            .fee_sponsor_budget_counters()
            .iter()
            .all(|(_, row)| row.spent == Quantity::from(57u32))
    );
    assert!(expired_private_sponsor_counters(&tx.world, &program, &currency, 2, 0).is_empty());
    assert_eq!(
        expired_private_sponsor_counters(&tx.world, &program, &currency, 3, 0).len(),
        1
    );
    assert_eq!(
        expired_private_sponsor_counters(&tx.world, &program, &currency, 6, 1).len(),
        3
    );
    // The recorded route default cannot re-admit an unenrolled customer.
    UnenrollFeeSponsorBeneficiary {
        program_id: program.clone(),
        beneficiary: BOB_ID.clone(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    assert_eq!(
        crate::execution_attempt::expect_completed_rejection(quote(&tx, ds).unwrap_err()).code(),
        FeeRejectionCode::BeneficiaryNotEligible
    );
    assert!(validate_builtin_native_query_permission(&tx.world, &BOB_ID, &request, 1).is_err());
    EnrollFeeSponsorBeneficiary {
        program_id: program.clone(),
        beneficiary: BOB_ID.clone(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    assert_eq!(
        quote(&tx, ds).unwrap().quote.capacities[&currency].beneficiary_epoch_remaining,
        Quantity::from(343u32)
    );
    let mut mismatched = tx.world.fee_sponsor_vaults().get(&vault).unwrap().clone();
    mismatched.balance = Quantity::from(444u32);
    tx.world
        .fee_sponsor_vaults
        .insert(vault.clone(), mismatched);
    assert!(crate::runtime::catalog::private_sponsorship::check_snapshot(&*tx.world).is_err());
    let failure = crate::execution_attempt::expect_completed_rejection(quote(&tx, ds).unwrap_err());
    assert_eq!(failure.code(), FeeRejectionCode::VaultInsufficient);
    assert!(!failure.reason().contains("443"));
    // Discarding this overlay also drops every debit, budget write and revocation.
    drop(tx);
    let tx = block.transaction();
    assert_eq!(
        tx.world.fee_sponsor_vaults().get(&vault).unwrap().balance,
        Quantity::from(500u32)
    );
    assert!(tx.world.fee_sponsor_budget_counters().is_empty());
    assert!(quote(&tx, ds).is_ok());
    drop(tx);

    // Exercise the fee-only consumer used after business rollback. It must
    // charge the same source once without any remaining business overlay.
    let mut business = block.transaction();
    bind(&mut business);
    business
        .begin_execution_fee_meter(&signed, bytes, ExecutionFeeExemption::Charged)
        .unwrap();
    business.record_execution_fee_instructions(1, 13).unwrap();
    business.close_execution_fee_meter();
    let charge = business.take_execution_fee_settlement().unwrap().unwrap();
    assert!(business.take_execution_fee_settlement().unwrap().is_none());
    drop(business);
    let mut fee_only = block.transaction();
    bind(&mut fee_only);
    assert!(matches!(charge.settle(&mut fee_only, &signed), Ok(true)));
    assert_eq!(
        fee_only
            .pending_nexus_fee_receipt
            .as_ref()
            .unwrap()
            .fee_amount,
        Quantity::from(57u32)
    );
    assert_eq!(
        fee_only
            .world
            .fee_sponsor_vaults()
            .get(&vault)
            .unwrap()
            .balance,
        Quantity::from(443u32)
    );
    assert!(fee_only.world.assets().get(&asset(&BOB_ID)).is_none());
    assert_eq!(
        fee_only.world.fee_sponsor_budget_counters().iter().count(),
        3
    );
}

#[test]
fn private_fee_sponsor_matches_only_payer_owned_local_payment_assets() {
    use iroha_data_model::isi::{
        AtomicSettlementEscrows, AtomicSettlementMovement, AtomicSettlementMovements, SettleAtomic,
        SettlementId, SettlementInstructionBox,
    };
    let (state, ds, currency) = root_fees::private_sponsor_fixture();
    let world = state.world_view();
    let scope = AssetBalanceScope::Dataspace(ds);
    let source = |account: &AccountId, bucket| {
        AssetId::with_scope(currency.clone(), account.clone(), bucket)
    };
    let recipient = |payer: &AccountId| {
        if payer == &*ALICE_ID {
            BOB_ID.clone()
        } else {
            ALICE_ID.clone()
        }
    };
    let settle = |payer: &AccountId, bucket, to: AccountId, amount: u32| -> InstructionBox {
        SettleAtomic::new(
            state.network_id,
            SettlementId::new(BOB_ID.clone(), "direct".parse().unwrap()),
            AtomicSettlementMovements::try_from(vec![AtomicSettlementMovement {
                source: source(payer, bucket),
                recipient: to,
                quantity: amount.into(),
            }])
            .unwrap(),
            AtomicSettlementEscrows::empty(),
            20u64.try_into().unwrap(),
            Metadata::default(),
        )
        .into()
    };
    let atomic = |payer: &AccountId, bucket| settle(payer, bucket, recipient(payer), 1);
    let transfer = |payer: &AccountId, bucket| -> InstructionBox {
        Transfer::asset_quantity(source(payer, bucket), 1u32, recipient(payer)).into()
    };
    let mut revision = FeeSponsorProgramRevision {
        program_id: FeeSponsorProgramId::new(ALICE_ID.clone(), "local".parse().unwrap()),
        revision: 1,
        eligibility: FeeSponsorEligibility::EnrolledOnly,
        rules: vec![FeeSponsorRule {
            id: "payments".parse().unwrap(),
            effect: FeeSponsorRuleEffect::Allow,
            selectors: [SettlementInstructionBox::WIRE_ID, TransferBox::WIRE_ID]
                .into_iter()
                .map(|wire| {
                    FeeSponsorRuleSelector::NativeInstruction(FeeSponsorNativeInstructionSelector {
                        wire_id: wire.to_owned(),
                        asset_definition_id: Some(currency.clone()),
                    })
                })
                .collect(),
        }],
        asset_budgets: vec![],
    };
    let check = |rules: &FeeSponsorProgramRevision, body: Vec<InstructionBox>| {
        let signed = TransactionBuilder::new(
            state.network_id,
            BOB_ID.clone(),
            FeePaymentIntent::sponsor(rules.program_id.clone(), 1, vec![], None),
        )
        .with_instructions(body)
        .sign(BOB_KEYPAIR.private_key());
        validate_fee_sponsor_rules(
            &world,
            rules,
            &BOB_ID,
            signed.payload(),
            fee_sponsor_multisig::RuleContext::admission(1),
        )
    };
    assert!(check(&revision, vec![atomic(&BOB_ID, scope)]).is_ok());
    assert!(check(&revision, vec![transfer(&BOB_ID, scope)]).is_ok());
    for body in [
        vec![atomic(&ALICE_ID, scope)],
        vec![transfer(&ALICE_ID, scope)],
        vec![atomic(&BOB_ID, AssetBalanceScope::Global)],
        vec![transfer(&BOB_ID, AssetBalanceScope::Global)],
        vec![atomic(&BOB_ID, scope), transfer(&BOB_ID, scope)],
    ] {
        assert!(check(&revision, body).is_err());
    }
    let mut limited = revision.clone();
    limited.rules[0].selectors = [SettlementInstructionBox::WIRE_ID, TransferBox::WIRE_ID]
        .into_iter()
        .map(|wire| {
            FeeSponsorRuleSelector::PrivatePayment(FeeSponsorPrivatePaymentSelector {
                wire_id: wire.to_owned(),
                asset_definition_id: currency.clone(),
                recipient: ALICE_ID.clone(),
                max_amount: Quantity::one(),
            })
        })
        .collect();
    assert!(check(&limited, vec![atomic(&BOB_ID, scope)]).is_ok());
    assert!(check(&limited, vec![transfer(&BOB_ID, scope)]).is_ok());
    for body in [
        vec![Transfer::asset_quantity(source(&BOB_ID, scope), 1u32, CARPENTER_ID.clone()).into()],
        vec![Transfer::asset_quantity(source(&BOB_ID, scope), 2u32, ALICE_ID.clone()).into()],
        vec![transfer(&BOB_ID, scope), transfer(&BOB_ID, scope)],
    ] {
        assert!(check(&limited, body).is_err());
    }
    limited.rules[0].effect = FeeSponsorRuleEffect::Deny;
    limited.rules.push(revision.rules[0].clone());
    // A deny covers its recipient at every principal, including above `max_amount`.
    let pay = |to: &AccountId, amount: u32| -> [InstructionBox; 2] {
        [
            Transfer::asset_quantity(source(&BOB_ID, scope), amount, to.clone()).into(),
            settle(&BOB_ID, scope, to.clone(), amount),
        ]
    };
    for paid in [1, 2].into_iter().flat_map(|amount| pay(&ALICE_ID, amount)) {
        let refused = check(&limited, vec![paid.clone()])
            .expect_err(&format!("the deny must refuse {paid:?}"));
        assert_eq!(
            crate::execution_attempt::expect_completed_rejection(refused).code(),
            FeeRejectionCode::OperationDenied
        );
    }
    for paid in pay(&CARPENTER_ID, 2) {
        assert!(check(&limited, vec![paid]).is_ok());
    }
    assert!(
        check(
            &limited,
            vec![transfer(&BOB_ID, scope), transfer(&BOB_ID, scope)]
        )
        .is_err()
    );
    let mut deny = revision.rules[0].clone();
    deny.effect = FeeSponsorRuleEffect::Deny;
    deny.id = "deny".parse().unwrap();
    revision.rules.push(deny);
    assert_eq!(
        crate::execution_attempt::expect_completed_rejection(
            check(&revision, vec![atomic(&BOB_ID, scope)]).unwrap_err()
        )
        .code(),
        FeeRejectionCode::OperationDenied
    );
}

#[test]
fn private_fee_sponsor_bootstrap_is_an_exact_once_only_self_registration() {
    let (state, _, _) = root_fees::private_sponsor_fixture();
    let world = state.world_view();
    let pair = iroha_crypto::KeyPair::from_seed(vec![0x34; 32], iroha_crypto::Algorithm::Ed25519);
    let fresh = AccountId::new(pair.public_key().clone());
    let revision = FeeSponsorProgramRevision {
        program_id: FeeSponsorProgramId::new(ALICE_ID.clone(), "onboard".parse().unwrap()),
        revision: 1,
        eligibility: FeeSponsorEligibility::EnrolledOnly,
        rules: vec![FeeSponsorRule {
            id: "join".parse().unwrap(),
            effect: FeeSponsorRuleEffect::Allow,
            selectors: vec![FeeSponsorRuleSelector::NativeInstruction(
                FeeSponsorNativeInstructionSelector {
                    wire_id: RegisterBox::WIRE_ID.into(),
                    asset_definition_id: None,
                },
            )],
        }],
        asset_budgets: vec![],
    };
    let check = |authority: &AccountId, body: Vec<InstructionBox>, context| {
        let tx = TransactionBuilder::new(
            state.network_id,
            authority.clone(),
            FeePaymentIntent::sponsor(revision.program_id.clone(), 1, vec![], None),
        )
        .with_instructions(body)
        .sign(if authority == &fresh {
            pair.private_key()
        } else {
            BOB_KEYPAIR.private_key()
        });
        validate_fee_sponsor_rules(&world, &revision, authority, tx.payload(), context)
    };
    let self_register =
        |id: &AccountId| -> InstructionBox { Register::account(Account::new(id.clone())).into() };
    let admission = fee_sponsor_multisig::RuleContext::admission(1);
    assert!(check(&fresh, vec![self_register(&fresh)], admission).is_ok());
    assert!(check(&BOB_ID, vec![self_register(&BOB_ID)], admission).is_err());
    assert!(
        check(
            &BOB_ID,
            vec![self_register(&BOB_ID)],
            fee_sponsor_multisig::RuleContext::settlement(2, None, 2)
        )
        .is_ok()
    );
    let revealed = Account::new(fresh.clone()).with_controller(Some(
        iroha_data_model::account::AccountController::single(pair.public_key().clone()),
    ));
    for body in [
        vec![self_register(&BOB_ID)],
        vec![self_register(&fresh), self_register(&fresh)],
        vec![Register::account(revealed).into()],
    ] {
        assert!(check(&fresh, body, admission).is_err());
    }
}

#[test]
fn private_fee_sponsor_registration_survives_both_scope_reviews_and_is_consumed() {
    let (state, ds, _) = root_fees::private_sponsor_fixture();
    // Registration also checks the ordinary signing policy on the predecessor.
    // The fee-only fixture does not author that policy.
    let mut parameters = crate::state::parameter_cell_block_for_testing(&state.world).unwrap();
    crate::state::set_parameter_cell_for_testing(
        &mut parameters,
        crate::sumeragi::test_chain::crypto_fixture_policy()
            .into_parameter()
            .unwrap(),
        state.world.sccp_committee_generations.allocation_budget(),
    )
    .unwrap();
    parameters.commit();
    let pair = iroha_crypto::KeyPair::from_seed(vec![0x34; 32], iroha_crypto::Algorithm::Ed25519);
    let fresh = AccountId::new(pair.public_key().clone());
    let instruction: InstructionBox = Register::account(Account::new(fresh.clone())).into();
    let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1000, 0));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"private bootstrap"));
    tx.current_dataspace_id = Some(ds);
    tx.world.current_dataspace_id = Some(ds);
    assert!(root_scope::ensure_instruction_scope(&instruction, &fresh, &mut tx).is_err());
    tx.private_sponsor_registration = Some(fresh.clone());
    root_scope::ensure_instruction_scope(&instruction, &fresh, &mut tx).unwrap();
    crate::smartcontracts::isi::execute_borrowed_instruction(&instruction, &fresh, &mut tx)
        .unwrap();
    assert!(tx.private_sponsor_registration.is_none());
    assert!(tx.world.accounts.get(&fresh).is_some());
    assert!(root_scope::ensure_instruction_scope(&instruction, &fresh, &mut tx).is_err());
}
