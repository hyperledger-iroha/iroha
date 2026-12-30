// Each fixture starts with a restricted currency and signed data space root.
#[test]
fn private_fee_sponsor_guard_blocks_new_credits_but_preserves_an_authorized_drain() {
    use crate::runtime::catalog::{private_sponsorship, release_catalog};

    let (state, ds, currency, _) = crate::executor::root_fees::private_sponsor_before_selection();
    let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1, 0));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"private sponsor guard"));
    tx.current_dataspace_id = Some(ds);
    tx.world.current_dataspace_id = Some(ds);
    let custody = crate::executor::root_fees::sponsor_vault_custody(&tx)
        .unwrap()
        .clone();
    let asset = |owner: &AccountId| {
        AssetId::with_scope(
            currency.clone(),
            owner.clone(),
            AssetBalanceScope::Dataspace(ds),
        )
    };
    let credit = || Transfer::asset_quantity(asset(&ALICE_ID), Quantity::one(), custody.clone());
    credit().execute(&ALICE_ID, &mut tx).unwrap();
    let (guard, definitions) = release_catalog()
        .unwrap()
        .signed_child_foundation(crate::runtime::guarded_child_foundation_selection_id().unwrap())
        .unwrap();
    private_sponsorship::check_transition(&*tx.world, tx.world.runtime_selection.get(), &guard)
        .unwrap();
    for (id, definition) in definitions {
        tx.world.runtime_definitions.insert(id, definition);
    }
    *tx.world.runtime_selection.get_mut() = guard;
    private_sponsorship::check_snapshot(&*tx.world).unwrap();
    assert!(private_sponsorship::check_foundation(&*tx.world).is_err());
    assert!(credit().execute(&ALICE_ID, &mut tx).is_err());
    Transfer::asset_quantity(asset(&custody), Quantity::one(), ALICE_ID.clone())
        .execute(&custody, &mut tx)
        .unwrap();
    private_sponsorship::check_foundation(&*tx.world).unwrap();
    assert!(tx.world.fee_sponsor_vaults.is_empty());
}

#[test]
fn private_fee_sponsor_staging_counts_selectors_across_rules() {
    use crate::runtime::catalog::private_sponsorship::MAX_REVISION_SELECTORS;
    use iroha_data_model::{
        isi::nexus::{CreateFeeSponsorProgram, StageFeeSponsorProgramRevision},
        nexus::{
            FeeSponsorNativeInstructionSelector, FeeSponsorProgram, FeeSponsorProgramId,
            FeeSponsorRuleSelector,
        },
    };

    let (state, ds, currency) = crate::executor::root_fees::private_sponsor_fixture();
    let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1, 0));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"private sponsor selector count"));
    tx.current_dataspace_id = Some(ds);
    tx.world.current_dataspace_id = Some(ds);
    let id = FeeSponsorProgramId::new(ALICE_ID.clone(), "selector_count".parse().unwrap());
    CreateFeeSponsorProgram {
        program: FeeSponsorProgram::new(id.clone(), ALICE_ID.clone()),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    let mut revision = fee_sponsor_revision_fixture(id, currency.clone(), 1);
    let mut rule = revision.rules[0].clone();
    rule.selectors = [
        iroha_data_model::isi::TransferBox::WIRE_ID,
        iroha_data_model::isi::SettlementInstructionBox::WIRE_ID,
    ]
    .map(|wire| {
        FeeSponsorRuleSelector::NativeInstruction(FeeSponsorNativeInstructionSelector {
            wire_id: wire.into(),
            asset_definition_id: Some(currency.clone()),
        })
    })
    .to_vec();

    // Counting rules or checking each rule separately would accept both revisions.
    assert_eq!(MAX_REVISION_SELECTORS, 256);
    revision.rules = (0..128)
        .map(|i| {
            let mut pair = rule.clone();
            pair.id = format!("pair_{i}").parse().unwrap();
            pair
        })
        .collect();
    let mut oversized = revision.clone();
    rule.selectors.truncate(1);
    oversized.rules.push(rule);
    oversized.validate().expect("valid rule IDs and selectors");
    let error = StageFeeSponsorProgramRevision {
        revision: oversized,
    }
    .execute(&ALICE_ID, &mut tx)
    .expect_err("reject the 257th selector across rules");
    assert!(
        format!("{error:?}").contains("too many private sponsor selectors"),
        "{error:?}"
    );
    StageFeeSponsorProgramRevision { revision }
        .execute(&ALICE_ID, &mut tx)
        .expect("the rejected revision must leave room for exactly 256 selectors");
}

#[test]
fn private_fee_sponsor_funding_and_exit_move_only_the_exact_custody_bucket() {
    use iroha_data_model::{
        isi::nexus::{
            ActivateFeeSponsorProgramRevision, BeginCloseFeeSponsorProgram, CloseFeeSponsorProgram,
            CreateFeeSponsorProgram, EnrollFeeSponsorBeneficiary, FundFeeSponsorProgram,
            PauseFeeSponsorProgram, StageFeeSponsorProgramRevision, UnenrollFeeSponsorBeneficiary,
            WithdrawFeeSponsorProgram,
        },
        nexus::{
            FeeSponsorNativeInstructionSelector, FeeSponsorProgram, FeeSponsorProgramId,
            FeeSponsorProgramLifecycle, FeeSponsorRuleSelector, FeeSponsorVaultKey,
        },
    };
    let (state, ds, currency) = crate::executor::root_fees::private_sponsor_fixture();
    let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1, 0));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"private sponsor funding"));
    tx.current_dataspace_id = Some(ds);
    tx.world.current_dataspace_id = Some(ds);
    let custody = crate::executor::root_fees::sponsor_vault_custody(&tx)
        .unwrap()
        .clone();
    let id = FeeSponsorProgramId::new(ALICE_ID.clone(), "local".parse().unwrap());
    let key = FeeSponsorVaultKey {
        program_id: id.clone(),
        asset_definition_id: currency.clone(),
    };
    let asset = |owner: &AccountId| {
        AssetId::with_scope(
            currency.clone(),
            owner.clone(),
            AssetBalanceScope::Dataspace(ds),
        )
    };
    let balance = |tx: &StateTransaction<'_, '_>, owner: &AccountId| {
        tx.world
            .assets
            .get(&asset(owner))
            .map_or_else(Quantity::zero, |v| v.as_ref().clone())
    };
    use crate::smartcontracts::isi::domain::isi::ensure_account_rekey_preserves_monetary_policy;
    // An unsolicited payout must not prevent another account from rekeying.
    assert!(
        CreateFeeSponsorProgram {
            program: FeeSponsorProgram::new(id.clone(), BOB_ID.clone()),
        }
        .execute(&ALICE_ID, &mut tx)
        .is_err()
    );
    let create = CreateFeeSponsorProgram {
        program: FeeSponsorProgram::new(id.clone(), ALICE_ID.clone()),
    };
    create.clone().execute(&ALICE_ID, &mut tx).unwrap();
    assert!(ensure_account_rekey_preserves_monetary_policy(&tx, &ALICE_ID).is_err());
    ensure_account_rekey_preserves_monetary_policy(&tx, &BOB_ID).unwrap();
    let mut revision = fee_sponsor_revision_fixture(id.clone(), currency.clone(), 1);
    revision.rules[0].selectors = [
        iroha_data_model::isi::TransferBox::WIRE_ID,
        iroha_data_model::isi::SettlementInstructionBox::WIRE_ID,
    ]
    .map(|wire| {
        FeeSponsorRuleSelector::NativeInstruction(FeeSponsorNativeInstructionSelector {
            wire_id: wire.into(),
            asset_definition_id: Some(currency.clone()),
        })
    })
    .to_vec();
    StageFeeSponsorProgramRevision {
        revision: revision.clone(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    let fund = FundFeeSponsorProgram {
        program_id: id.clone(),
        asset_definition_id: currency.clone(),
        amount: Quantity::from(40_u32),
    };
    tx.world.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
    assert!(fund.clone().execute(&ALICE_ID, &mut tx).is_err());
    tx.world.current_dataspace_id = Some(ds);
    assert!(tx.world.fee_sponsor_vaults.get(&key).is_none());
    assert!(fund.clone().execute(&BOB_ID, &mut tx).is_err());
    fund.execute(&ALICE_ID, &mut tx).unwrap();
    let activate = ActivateFeeSponsorProgramRevision {
        program_id: id.clone(),
        revision: 1,
        activate_at_height: 2,
    };
    assert!(activate.clone().execute(&ALICE_ID, &mut tx).is_err());
    let enroll = EnrollFeeSponsorBeneficiary {
        program_id: id.clone(),
        beneficiary: BOB_ID.clone(),
    };
    enroll.clone().execute(&ALICE_ID, &mut tx).unwrap();
    activate.execute(&ALICE_ID, &mut tx).unwrap();
    revision.revision = 2;
    revision.asset_budgets[0].epoch_length_blocks = NonZeroU64::new(200).unwrap();
    assert!(
        StageFeeSponsorProgramRevision { revision }
            .execute(&ALICE_ID, &mut tx)
            .is_err()
    );
    assert_eq!(
        tx.world
            .fee_sponsor_programs
            .get(&id)
            .unwrap()
            .active_revision,
        Some(1)
    );
    // Neither the custody key nor the issuer may bypass the program ledger.
    for (from, to) in [(&custody, &*BOB_ID), (&*ALICE_ID, &custody)] {
        assert!(
            Transfer::asset_quantity(asset(from), Quantity::one(), to.clone())
                .execute(from, &mut tx)
                .is_err()
        );
    }
    assert!(
        Burn::asset_quantity(Quantity::one(), asset(&custody))
            .execute(&custody, &mut tx)
            .is_err()
    );
    assert!(
        Mint::asset_quantity(Quantity::one(), asset(&custody))
            .execute(&ALICE_ID, &mut tx)
            .is_err()
    );
    let withdraw = WithdrawFeeSponsorProgram {
        program_id: id.clone(),
        asset_definition_id: currency.clone(),
        amount: Quantity::from(40_u32),
    };
    assert!(withdraw.clone().execute(&ALICE_ID, &mut tx).is_err());
    PauseFeeSponsorProgram {
        program_id: id.clone(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    BeginCloseFeeSponsorProgram {
        program_id: id.clone(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    assert!(enroll.execute(&ALICE_ID, &mut tx).is_err());
    assert!(withdraw.clone().execute(&BOB_ID, &mut tx).is_err());
    tx.current_dataspace_id = None;
    assert!(withdraw.clone().execute(&ALICE_ID, &mut tx).is_err());
    tx.current_dataspace_id = Some(ds);
    // The debit independently refuses a payout inconsistent with its original program.
    let program = tx.world.fee_sponsor_programs.get(&id).unwrap().clone();
    let mut redirected = program.clone();
    redirected.payout_account = BOB_ID.clone();
    tx.world.fee_sponsor_programs.insert(id.clone(), redirected);
    let error = withdraw.clone().execute(&ALICE_ID, &mut tx).unwrap_err();
    assert!(format!("{error:?}").contains("must return to the sponsor"));
    tx.world.fee_sponsor_programs.insert(id.clone(), program);
    assert_eq!(
        tx.world.fee_sponsor_vaults.get(&key).unwrap().balance,
        Quantity::from(40_u32)
    );
    assert_eq!(balance(&tx, &custody), Quantity::from(40_u32));
    assert_eq!(balance(&tx, &ALICE_ID), Quantity::from(960_u32));
    assert_eq!(balance(&tx, &BOB_ID), Quantity::zero());
    withdraw.execute(&ALICE_ID, &mut tx).unwrap();
    assert!(tx.world.fee_sponsor_vaults.get(&key).is_none());
    assert_eq!(balance(&tx, &custody), Quantity::zero());
    assert_eq!(balance(&tx, &ALICE_ID), Quantity::from(1000_u32));
    assert_eq!(balance(&tx, &BOB_ID), Quantity::zero());
    assert!(
        tx.world
            .assets
            .get(&AssetId::new(currency.clone(), custody))
            .is_none()
    );
    assert_eq!(
        tx.world
            .asset_definition(&currency)
            .unwrap()
            .total_quantity(),
        &Quantity::from(1000_u32)
    );
    UnenrollFeeSponsorBeneficiary {
        program_id: id.clone(),
        beneficiary: BOB_ID.clone(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    // The final fee can have left an explicit zero and a large last epoch.
    // Repeated close calls must not touch a neighboring program's counters.
    use iroha_data_model::nexus::{
        FeeSponsorBlockBudgetWindow, FeeSponsorBudgetCounter, FeeSponsorBudgetCounterKey,
        FeeSponsorBudgetWindow, FeeSponsorVault,
    };
    tx.world.fee_sponsor_vaults.insert(
        key.clone(),
        FeeSponsorVault {
            key: key.clone(),
            balance: Quantity::zero(),
        },
    );
    let counter = |program_id, height| FeeSponsorBudgetCounterKey {
        program_id,
        asset_definition_id: currency.clone(),
        window: FeeSponsorBudgetWindow::Block(FeeSponsorBlockBudgetWindow { height }),
    };
    let other = counter(
        FeeSponsorProgramId::new(ALICE_ID.clone(), "other".parse().unwrap()),
        1,
    );
    for row in (1..=65)
        .map(|h| counter(id.clone(), h))
        .chain([other.clone()])
    {
        tx.world.fee_sponsor_budget_counters.insert(
            row.clone(),
            FeeSponsorBudgetCounter {
                key: row,
                spent: Quantity::one(),
            },
        );
    }
    let close = CloseFeeSponsorProgram {
        program_id: id.clone(),
    };
    close.clone().execute(&ALICE_ID, &mut tx).unwrap();
    assert_eq!(
        tx.world.fee_sponsor_programs.get(&id).unwrap().lifecycle,
        FeeSponsorProgramLifecycle::Closing
    );
    assert_eq!(tx.world.fee_sponsor_budget_counters.iter().count(), 2);
    close.execute(&ALICE_ID, &mut tx).unwrap();
    assert_eq!(tx.world.fee_sponsor_budget_counters.iter().count(), 1);
    assert!(tx.world.fee_sponsor_budget_counters.get(&other).is_some());
    assert!(tx.world.fee_sponsor_vaults.get(&key).is_none());
    assert_eq!(
        tx.world.fee_sponsor_programs.get(&id).unwrap().lifecycle,
        FeeSponsorProgramLifecycle::Closed
    );
    assert!(create.execute(&ALICE_ID, &mut tx).is_err());
    ensure_account_rekey_preserves_monetary_policy(&tx, &ALICE_ID).unwrap();
}

#[test]
fn private_fee_sponsor_refuses_unscoped_programs_assets_and_leases_and_can_cancel_staging() {
    use iroha_data_model::{
        isi::nexus::{
            BeginCloseFeeSponsorProgram, CreateFeeSponsorProgram, FundFeeSponsorProgram,
            RegisterVerifiedFeeSponsorVaultAllocation, StageFeeSponsorProgramRevision,
            WithdrawFeeSponsorProgram,
        },
        nexus::{
            FeeSponsorContractSelector, FeeSponsorEligibility, FeeSponsorMultisigOperation,
            FeeSponsorMultisigSelector, FeeSponsorNativeInstructionSelector, FeeSponsorProgram,
            FeeSponsorProgramId, FeeSponsorRuleSelector, ProofBlob,
        },
    };
    let (state, ds, currency) = crate::executor::root_fees::private_sponsor_fixture();
    let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1, 0));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"private sponsor exit"));
    tx.current_dataspace_id = Some(ds);
    tx.world.current_dataspace_id = Some(ds);
    let custody = crate::executor::root_fees::sponsor_vault_custody(&tx)
        .unwrap()
        .clone();
    let id = FeeSponsorProgramId::new(ALICE_ID.clone(), "staging".parse().unwrap());
    for (sponsor, payout) in [(&custody, &custody), (&*ALICE_ID, &custody)] {
        assert!(
            CreateFeeSponsorProgram {
                program: FeeSponsorProgram::new(
                    FeeSponsorProgramId::new(sponsor.clone(), id.name.clone()),
                    payout.clone()
                )
            }
            .execute(sponsor, &mut tx)
            .is_err()
        );
    }
    CreateFeeSponsorProgram {
        program: FeeSponsorProgram::new(id.clone(), ALICE_ID.clone()),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    let mut revision = fee_sponsor_revision_fixture(id.clone(), currency.clone(), 1);
    assert!(
        StageFeeSponsorProgramRevision {
            revision: revision.clone()
        }
        .execute(&ALICE_ID, &mut tx)
        .is_err()
    );
    for (wire, definition) in [
        (iroha_data_model::isi::TransferBox::WIRE_ID, None),
        (
            iroha_data_model::isi::SettlementInstructionBox::WIRE_ID,
            None,
        ),
        (
            iroha_data_model::isi::TransferAssetBatch::WIRE_ID,
            Some(currency.clone()),
        ),
        (iroha_data_model::isi::CustomInstruction::WIRE_ID, None),
        (iroha_data_model::isi::ExecuteTrigger::WIRE_ID, None),
        (
            iroha_data_model::isi::RegisterBox::WIRE_ID,
            Some(currency.clone()),
        ),
        (iroha_data_model::isi::Log::WIRE_ID, Some(currency.clone())),
    ] {
        revision.rules[0].selectors = vec![FeeSponsorRuleSelector::NativeInstruction(
            FeeSponsorNativeInstructionSelector {
                wire_id: wire.into(),
                asset_definition_id: definition,
            },
        )];
        let error = StageFeeSponsorProgramRevision {
            revision: revision.clone(),
        }
        .execute(&ALICE_ID, &mut tx)
        .unwrap_err();
        assert!(
            format!("{error:?}").contains("private native sponsorship"),
            "{wire}: {error:?}"
        );
    }
    for operation in [
        FeeSponsorMultisigOperation::Propose,
        FeeSponsorMultisigOperation::Approve,
    ] {
        revision.rules[0].selectors = vec![FeeSponsorRuleSelector::Multisig(
            FeeSponsorMultisigSelector {
                operations: vec![operation],
                account_ids: vec![BOB_ID.clone()],
            },
        )];
        let error = StageFeeSponsorProgramRevision {
            revision: revision.clone(),
        }
        .execute(&ALICE_ID, &mut tx)
        .unwrap_err();
        assert!(format!("{error:?}").contains("enrolled exact contract call"));
    }
    revision.rules[0].selectors = vec![FeeSponsorRuleSelector::NativeInstruction(
        FeeSponsorNativeInstructionSelector {
            wire_id: iroha_data_model::isi::wire_id_of::<iroha_data_model::isi::Log>()
                .unwrap()
                .into(),
            asset_definition_id: None,
        },
    )];
    revision.eligibility = FeeSponsorEligibility::EnrolledOrRouteDefault;
    assert!(
        StageFeeSponsorProgramRevision {
            revision: revision.clone()
        }
        .execute(&ALICE_ID, &mut tx)
        .is_err()
    );
    revision.eligibility = FeeSponsorEligibility::EnrolledOnly;
    let foreign: AssetDefinitionId = "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap();
    tx.world.asset_definitions.insert(
        foreign.clone(),
        AssetDefinition::numeric(
            foreign.clone(),
            "Global".to_owned(),
            AssetBalancePolicy::Global,
            None,
        )
        .build(&ALICE_ID),
    );
    let domain = DomainId::parse_fully_qualified("merchant.foreign").unwrap();
    let restricted =
        AssetDefinitionId::derive_from_components(domain.clone(), "tokens".parse().unwrap());
    tx.world.asset_definitions.insert(
        restricted.clone(),
        AssetDefinition::numeric(
            restricted.clone(),
            "Foreign".to_owned(),
            AssetBalancePolicy::DataspaceRestricted,
            Some(domain),
        )
        .build(&ALICE_ID),
    );
    for wire in [
        iroha_data_model::isi::TransferBox::WIRE_ID,
        iroha_data_model::isi::SettlementInstructionBox::WIRE_ID,
    ] {
        for definition in [&foreign, &restricted] {
            let mut outside = revision.clone();
            outside.rules[0].selectors = vec![FeeSponsorRuleSelector::NativeInstruction(
                FeeSponsorNativeInstructionSelector {
                    wire_id: wire.into(),
                    asset_definition_id: Some(definition.clone()),
                },
            )];
            let error = StageFeeSponsorProgramRevision { revision: outside }
                .execute(&ALICE_ID, &mut tx)
                .unwrap_err();
            assert!(
                format!("{error:?}").contains("restricted payment asset"),
                "{wire}: {error:?}"
            );
        }
    }
    let mut bad_currency = revision.clone();
    bad_currency.asset_budgets[0].asset_definition_id = foreign.clone();
    assert!(
        StageFeeSponsorProgramRevision {
            revision: bad_currency
        }
        .execute(&ALICE_ID, &mut tx)
        .is_err()
    );
    let mut contract = FeeSponsorContractSelector {
        contract_address: ContractAddress::derive(
            tx.network_id(),
            &ALICE_ID,
            1,
            DataSpaceId::UNIVERSAL,
        )
        .unwrap(),
        code_hash: Hash::new(b"private sponsor contract"),
        entrypoints: vec!["pay".into()],
    };
    tx.world
        .contract_instances
        .insert(contract.contract_address.clone(), contract.code_hash);
    for selector in [
        FeeSponsorRuleSelector::ContractCall(contract.clone()),
        FeeSponsorRuleSelector::EnrolledMultisigContractCall(contract.clone()),
    ] {
        revision.rules[0].selectors = vec![selector];
        let error = StageFeeSponsorProgramRevision {
            revision: revision.clone(),
        }
        .execute(&ALICE_ID, &mut tx)
        .unwrap_err();
        assert!(format!("{error:?}").contains("exact local contract entrypoints"));
    }
    contract.contract_address = ContractAddress::derive(tx.network_id(), &ALICE_ID, 2, ds).unwrap();
    tx.world
        .contract_instances
        .insert(contract.contract_address.clone(), contract.code_hash);
    revision.rules[0].selectors = vec![
        FeeSponsorRuleSelector::ContractCall(contract.clone()),
        FeeSponsorRuleSelector::EnrolledMultisigContractCall(contract),
    ];
    revision.asset_budgets[0].reserve_floor = Quantity::from(10_u32);
    StageFeeSponsorProgramRevision { revision }
        .execute(&ALICE_ID, &mut tx)
        .unwrap();
    let mut fund = FundFeeSponsorProgram {
        program_id: id.clone(),
        asset_definition_id: foreign,
        amount: Quantity::one(),
    };
    assert!(fund.clone().execute(&ALICE_ID, &mut tx).is_err());
    fund.asset_definition_id = currency.clone();
    fund.execute(&ALICE_ID, &mut tx).unwrap();
    let error = RegisterVerifiedFeeSponsorVaultAllocation {
        program_id: id.clone(),
        program_revision: 1,
        asset_definition_id: currency.clone(),
        verified_allocation: Quantity::one(),
        source_dataspace_id: ds,
        source_height: 1,
        source_state_root: Hash::new(b"source"),
        expires_at_height: 10,
        lease_id: Hash::new(b"lease"),
        manifest_root: [1; 32],
        proof_blob: ProofBlob {
            payload: vec![1],
            expiry_slot: None,
        },
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap_err();
    assert!(format!("{error:?}").contains("cannot issue relay allocations"));
    BeginCloseFeeSponsorProgram {
        program_id: id.clone(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    WithdrawFeeSponsorProgram {
        program_id: id,
        asset_definition_id: currency.clone(),
        amount: Quantity::one(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    let original =
        AssetId::with_scope(currency, ALICE_ID.clone(), AssetBalanceScope::Dataspace(ds));
    assert_eq!(
        tx.world.assets.get(&original).unwrap().as_ref(),
        &Quantity::from(1000_u32)
    );
}

#[test]
fn private_fee_sponsor_selector_limit_counts_all_rules_and_rejects_one_more() {
    use crate::runtime::catalog::private_sponsorship::MAX_REVISION_SELECTORS;
    use iroha_data_model::{
        isi::nexus::{CreateFeeSponsorProgram, StageFeeSponsorProgramRevision},
        nexus::{
            FeeSponsorNativeInstructionSelector, FeeSponsorProgram, FeeSponsorProgramId,
            FeeSponsorProgramRevisionKey, FeeSponsorRule, FeeSponsorRuleEffect,
            FeeSponsorRuleSelector,
        },
    };
    let (state, ds, currency) = crate::executor::root_fees::private_sponsor_fixture();
    let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1, 0));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"private sponsor selector cap"));
    tx.current_dataspace_id = Some(ds);
    tx.world.current_dataspace_id = Some(ds);
    let id = FeeSponsorProgramId::new(ALICE_ID.clone(), "bounded".parse().unwrap());
    CreateFeeSponsorProgram {
        program: FeeSponsorProgram::new(id.clone(), ALICE_ID.clone()),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();

    let mut revision = fee_sponsor_revision_fixture(id.clone(), currency.clone(), 1);
    let payment = |wire: &str| {
        FeeSponsorRuleSelector::NativeInstruction(FeeSponsorNativeInstructionSelector {
            wire_id: wire.into(),
            asset_definition_id: Some(currency.clone()),
        })
    };
    // Each rule has a distinct ID and no repeated selector. The extra selector
    // leaves the number of rules unchanged and is valid on this private root.
    assert_eq!(MAX_REVISION_SELECTORS, 256);
    revision.rules = (0..MAX_REVISION_SELECTORS)
        .map(|i| FeeSponsorRule {
            id: format!("rule{i}").parse().unwrap(),
            effect: FeeSponsorRuleEffect::Allow,
            selectors: vec![payment(iroha_data_model::isi::TransferBox::WIRE_ID)],
        })
        .collect();
    let mut oversized = revision.clone();
    oversized.rules[0].selectors.push(payment(
        iroha_data_model::isi::SettlementInstructionBox::WIRE_ID,
    ));
    oversized.validate().unwrap();
    let error = StageFeeSponsorProgramRevision {
        revision: oversized,
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap_err();
    assert!(
        format!("{error:?}").contains("too many private sponsor selectors for bounded activation"),
        "{error:?}"
    );
    let key = FeeSponsorProgramRevisionKey::new(id.clone(), 1);
    assert!(tx.world.fee_sponsor_program_revisions.get(&key).is_none());
    assert_eq!(
        tx.world
            .fee_sponsor_programs
            .get(&id)
            .unwrap()
            .staged_revision,
        None
    );

    StageFeeSponsorProgramRevision { revision }
        .execute(&ALICE_ID, &mut tx)
        .unwrap();
    assert_eq!(
        tx.world
            .fee_sponsor_programs
            .get(&id)
            .unwrap()
            .staged_revision,
        Some(1)
    );
    let stored = tx.world.fee_sponsor_program_revisions.get(&key).unwrap();
    assert_eq!(
        stored
            .rules
            .iter()
            .map(|rule| rule.selectors.len())
            .sum::<usize>(),
        MAX_REVISION_SELECTORS
    );
}

#[test]
fn private_fee_sponsor_due_height_rechecks_readiness_and_indexes_only_live_requests() {
    use crate::runtime::catalog::private_sponsorship::{
        MAX_ACTIVATIONS_PER_HEIGHT, activation_ready,
    };
    use iroha_data_model::{
        isi::nexus::{
            ActivateFeeSponsorProgramRevision, BeginCloseFeeSponsorProgram,
            CreateFeeSponsorProgram, EnrollFeeSponsorBeneficiary, FundFeeSponsorProgram,
            StageFeeSponsorProgramRevision, UnenrollFeeSponsorBeneficiary,
        },
        nexus::{
            FeeSponsorBeneficiaryLimit, FeeSponsorNativeInstructionSelector,
            FeeSponsorPrivatePaymentSelector, FeeSponsorProgram, FeeSponsorProgramId,
            FeeSponsorRuleSelector, FeeSponsorVaultKey,
        },
    };
    let (state, ds, currency) = crate::executor::root_fees::private_sponsor_fixture();
    let mut block = state.block(BlockHeader::new(2.try_into().unwrap(), None, None, 1, 0));
    let mut tx = block.transaction_for_fastpq_testing(Hash::new(b"private sponsor activation"));
    tx.current_dataspace_id = Some(ds);
    tx.world.current_dataspace_id = Some(ds);
    let id = FeeSponsorProgramId::new(ALICE_ID.clone(), "scheduled".parse().unwrap());
    CreateFeeSponsorProgram {
        program: FeeSponsorProgram::new(id.clone(), ALICE_ID.clone()),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    let mut revision = fee_sponsor_revision_fixture(id.clone(), currency.clone(), 1);
    let payment = |asset| {
        FeeSponsorRuleSelector::PrivatePayment(FeeSponsorPrivatePaymentSelector {
            wire_id: iroha_data_model::isi::TransferBox::WIRE_ID.to_owned(),
            asset_definition_id: asset,
            recipient: ALICE_ID.clone(),
            max_amount: Quantity::one(),
        })
    };
    revision.rules[0].selectors = vec![
        payment("66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap()),
        FeeSponsorRuleSelector::NativeInstruction(FeeSponsorNativeInstructionSelector {
            wire_id: iroha_data_model::isi::RegisterBox::WIRE_ID.into(),
            asset_definition_id: None,
        }),
        FeeSponsorRuleSelector::BeneficiaryLimit(FeeSponsorBeneficiaryLimit {
            beneficiary: BOB_ID.clone(),
            per_epoch: Quantity::one(),
        }),
    ];
    assert!(
        StageFeeSponsorProgramRevision {
            revision: revision.clone()
        }
        .execute(&ALICE_ID, &mut tx)
        .is_err()
    );
    revision.rules[0].selectors[0] = payment(currency.clone());
    StageFeeSponsorProgramRevision {
        revision: revision.clone(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    revision.revision = 2;
    StageFeeSponsorProgramRevision {
        revision: revision.clone(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    FundFeeSponsorProgram {
        program_id: id.clone(),
        asset_definition_id: currency.clone(),
        amount: Quantity::one(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    let enroll = EnrollFeeSponsorBeneficiary {
        program_id: id.clone(),
        beneficiary: BOB_ID.clone(),
    };
    enroll.clone().execute(&ALICE_ID, &mut tx).unwrap();
    let mut activate = ActivateFeeSponsorProgramRevision {
        program_id: id.clone(),
        revision: 2,
        activate_at_height: 8,
    };
    for i in 0..MAX_ACTIVATIONS_PER_HEIGHT {
        let full = FeeSponsorProgramId::new(ALICE_ID.clone(), format!("other{i}").parse().unwrap());
        tx.world.fee_sponsor_activation_index.insert((8, full), ());
    }
    assert!(activate.clone().execute(&ALICE_ID, &mut tx).is_err());
    activate.activate_at_height = 9;
    activate.clone().execute(&ALICE_ID, &mut tx).unwrap();
    assert!(activation_ready(&*tx.world, &id, 2, 9));
    revision.revision = 3;
    assert!(
        StageFeeSponsorProgramRevision { revision }
            .execute(&ALICE_ID, &mut tx)
            .is_err()
    );
    let vault = FeeSponsorVaultKey {
        program_id: id.clone(),
        asset_definition_id: currency,
    };
    let previous = tx.world.fee_sponsor_vaults.get(&vault).unwrap().clone();
    tx.world.fee_sponsor_vaults.remove(vault.clone());
    assert!(!activation_ready(&*tx.world, &id, 2, 9));
    tx.world.fee_sponsor_vaults.insert(vault, previous);
    UnenrollFeeSponsorBeneficiary {
        program_id: id.clone(),
        beneficiary: BOB_ID.clone(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    assert!(!activation_ready(&*tx.world, &id, 2, 9));
    enroll.execute(&ALICE_ID, &mut tx).unwrap();
    activate.activate_at_height = 10;
    activate.execute(&ALICE_ID, &mut tx).unwrap();
    assert!(
        tx.world
            .fee_sponsor_activation_index
            .get(&(9, id.clone()))
            .is_none()
    );
    assert!(
        tx.world
            .fee_sponsor_activation_index
            .get(&(10, id.clone()))
            .is_some()
    );
    BeginCloseFeeSponsorProgram {
        program_id: id.clone(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
    assert!(
        tx.world
            .fee_sponsor_activation_index
            .get(&(10, id))
            .is_none()
    );
}
