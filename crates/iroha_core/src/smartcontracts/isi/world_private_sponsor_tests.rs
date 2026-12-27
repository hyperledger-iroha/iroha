// Each fixture selects the private fee program owner on a World that already
// has its restricted currency and a signed data space root.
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
    CloseFeeSponsorProgram {
        program_id: id.clone(),
    }
    .execute(&ALICE_ID, &mut tx)
    .unwrap();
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
        (iroha_data_model::isi::RegisterBox::WIRE_ID, None),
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
