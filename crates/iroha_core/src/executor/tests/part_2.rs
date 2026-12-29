fn pipeline_fee_state_fixture() -> (
    State,
    KeyPair,
    AccountId,
    AccountId,
    AccountId,
    AssetDefinitionId,
    AssetDefinitionId,
) {
    let (authority, authority_keypair) = gen_account_in("pipeline_fee");
    let (initial_tech, _) = gen_account_in("pipeline_fee");
    let (updated_tech, _) = gen_account_in("pipeline_fee");
    let domain_id = DomainId::try_new("pipeline_fee", "universal").expect("pipeline fee domain");
    let gas_asset = AssetDefinitionId::new(
        domain_id.clone(),
        "gas".parse().expect("pipeline gas asset name"),
    );
    let alternate_asset = AssetDefinitionId::new(
        domain_id.clone(),
        "alternate".parse().expect("alternate gas asset name"),
    );
    let mut world = World::with_assets(
        [Domain::new(domain_id).build(&authority)],
        [
            Account::new(authority.clone()).build(&authority),
            Account::new(initial_tech.clone()).build(&authority),
            Account::new(updated_tech.clone()).build(&authority),
        ],
        [
            AssetDefinition::numeric(gas_asset.clone())
                .with_name("pipeline gas".to_owned())
                .with_balance_scope_policy(AssetBalancePolicy::Global)
                .build(&authority),
            AssetDefinition::numeric(alternate_asset.clone())
                .with_name("alternate gas".to_owned())
                .with_balance_scope_policy(AssetBalancePolicy::Global)
                .build(&authority),
        ],
        [Asset::new(
            AssetId::new(gas_asset.clone(), authority.clone()),
            Quantity::from(1_000_000_u32),
        )],
        [],
    );
    seed_test_asset_supply(&mut world, &gas_asset);
    seed_test_asset_supply(&mut world, &alternate_asset);
    world.account_permissions.insert(
        authority.clone(),
        BTreeSet::from([executor_permission::parameter::CanSetParameters.into()]),
    );
    let state = state_for_executor_testing(world);
    (
        state,
        authority_keypair,
        authority,
        initial_tech,
        updated_tech,
        gas_asset,
        alternate_asset,
    )
}

fn configure_pipeline_fee_snapshot(
    state_transaction: &mut StateTransaction<'_, '_>,
    tech_account: &AccountId,
    gas_asset: &AssetDefinitionId,
    units_per_gas: u64,
) {
    let gas_asset = gas_asset.canonical_address();
    state_transaction.pipeline.gas.tech_account_id = tech_account.to_string();
    state_transaction.pipeline.gas.accepted_assets = vec![gas_asset.clone()];
    state_transaction.pipeline.gas.units_per_gas =
        vec![iroha_config::parameters::actual::GasRate {
            asset: gas_asset,
            units_per_gas,
            twap_local_per_xor: Numeric::one(),
            liquidity: GasLiquidity::Tier1,
            volatility: GasVolatility::Stable,
        }];
}

fn sponsored_pipeline_fee_fixture(
    lease_allocation: Option<Quantity>,
) -> (
    State,
    SignedTransaction,
    AccountId,
    AccountId,
    AccountId,
    AssetDefinitionId,
    FeeSponsorProgramId,
    Hash,
) {
    let (sponsor, _) = gen_account_in("sponsored_pipeline_fee");
    let (beneficiary, beneficiary_keypair) = gen_account_in("sponsored_pipeline_fee");
    let (custody, _) = gen_account_in("sponsored_pipeline_fee");
    let (tech_account, _) = gen_account_in("sponsored_pipeline_fee");
    let domain_id = DomainId::try_new("sponsored_pipeline_fee", "universal")
        .expect("sponsored pipeline fee domain");
    let asset_definition_id = AssetDefinitionId::new(
        domain_id.clone(),
        "gas".parse().expect("sponsored pipeline gas asset name"),
    );
    let instruction =
        InstructionBox::from(Log::new(Level::INFO, "sponsored pipeline gas".to_owned()));
    let wire_id = iroha_data_model::isi::instruction_wire_id(&instruction)
        .expect("Log instruction has a registered wire id")
        .to_owned();
    let program_id = FeeSponsorProgramId::new(
        sponsor.clone(),
        "pipeline".parse().expect("sponsor program name"),
    );
    let mut world = World::with_assets(
        [Domain::new(domain_id).build(&sponsor)],
        [
            Account::new(sponsor.clone()).build(&sponsor),
            Account::new(beneficiary.clone()).build(&sponsor),
            Account::new(custody.clone()).build(&sponsor),
            Account::new(tech_account.clone()).build(&sponsor),
        ],
        [AssetDefinition::numeric(asset_definition_id.clone())
            .with_name("sponsored pipeline gas".to_owned())
            .with_balance_scope_policy(AssetBalancePolicy::Global)
            .build(&sponsor)],
        [Asset::new(
            AssetId::new(asset_definition_id.clone(), custody.clone()),
            Quantity::from(10_u32),
        )],
        [],
    );
    seed_test_asset_supply(&mut world, &asset_definition_id);
    let mut program = iroha_data_model::nexus::FeeSponsorProgram::new(program_id.clone());
    program.lifecycle = FeeSponsorProgramLifecycle::Active;
    program.active_revision = Some(1);
    world
        .fee_sponsor_programs
        .insert(program_id.clone(), program);
    world.fee_sponsor_program_revisions.insert(
        FeeSponsorProgramRevisionKey::new(program_id.clone(), 1),
        FeeSponsorProgramRevision {
            program_id: program_id.clone(),
            revision: 1,
            eligibility: FeeSponsorEligibility::EnrolledOnly,
            rules: vec![iroha_data_model::nexus::FeeSponsorRule {
                id: "allow_log".parse().expect("sponsor rule id"),
                effect: FeeSponsorRuleEffect::Allow,
                selectors: vec![FeeSponsorRuleSelector::NativeInstruction(
                    iroha_data_model::nexus::FeeSponsorNativeInstructionSelector {
                        wire_id,
                        asset_definition_id: None,
                    },
                )],
            }],
            asset_budgets: vec![iroha_data_model::nexus::FeeSponsorAssetBudget {
                asset_definition_id: asset_definition_id.clone(),
                per_transaction: Quantity::from(10_u32),
                per_block: Quantity::from(10_u32),
                per_program_epoch: Quantity::from(10_u32),
                per_beneficiary_epoch: Quantity::from(10_u32),
                reserve_floor: Quantity::zero(),
                epoch_length_blocks: nonzero!(1_u64),
            }],
        },
    );
    let enrollment_key = FeeSponsorEnrollmentKey {
        program_id: program_id.clone(),
        beneficiary: beneficiary.clone(),
    };
    world.fee_sponsor_enrollments.insert(
        enrollment_key.clone(),
        iroha_data_model::nexus::FeeSponsorEnrollment {
            key: enrollment_key,
            enrolled_at_height: 1,
        },
    );
    let vault_key = FeeSponsorVaultKey {
        program_id: program_id.clone(),
        asset_definition_id: asset_definition_id.clone(),
    };
    world.fee_sponsor_vaults.insert(
        vault_key.clone(),
        iroha_data_model::nexus::FeeSponsorVault {
            key: vault_key,
            balance: Quantity::from(10_u32),
        },
    );
    let lease_id = Hash::new(b"sponsored-pipeline-fee-lease");
    if let Some(allocation) = lease_allocation {
        insert_relay_allocation(
            &mut world,
            &relay_allocation_fixture(
                program_id.clone(),
                1,
                asset_definition_id.clone(),
                allocation,
                DataSpaceId::UNIVERSAL,
                20,
                lease_id,
            ),
        );
    }
    let state = state_for_executor_testing(world);
    let transaction = TransactionBuilder::new(
        state.chain_id.clone(),
        beneficiary.clone(),
        FeePaymentIntent::sponsor(
            program_id.clone(),
            1,
            vec![FeeChargeLimit::new(
                FeeChargeKind::PipelineGas,
                asset_definition_id.clone(),
                Quantity::from(2_u32),
            )],
            None,
        ),
    )
    .with_instructions([instruction])
    .sign(beneficiary_keypair.private_key());
    (
        state,
        transaction,
        beneficiary,
        custody,
        tech_account,
        asset_definition_id,
        program_id,
        lease_id,
    )
}

fn configure_sponsored_pipeline_fee_transaction(
    state_transaction: &mut StateTransaction<'_, '_>,
    custody: &AccountId,
    tech_account: &AccountId,
    asset_definition_id: &AssetDefinitionId,
    settlement_mode: iroha_config::parameters::actual::NexusFeeSettlementMode,
) {
    state_transaction.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);
    state_transaction.tx_call_hash = Some(Hash::new(b"sponsored-pipeline-fee-call"));
    state_transaction.nexus.enabled = true;
    state_transaction.nexus.fees.per_gas_unit_fee = Quantity::zero();
    state_transaction
        .nexus
        .fees
        .sponsor_vault_custody_account_id = custody.clone();
    state_transaction.nexus.fees.settlement_mode = settlement_mode;
    configure_pipeline_fee_snapshot(state_transaction, tech_account, asset_definition_id, 1);
}

fn configure_direct_nexus_fee_snapshot(
    state_transaction: &mut StateTransaction<'_, '_>,
    fee_asset: &AssetDefinitionId,
) {
    state_transaction.nexus.enabled = true;
    state_transaction.nexus.fees.settlement_mode =
        iroha_config::parameters::actual::NexusFeeSettlementMode::Direct;
    state_transaction.nexus.fees.fee_asset_id = fee_asset.canonical_address();
    state_transaction.nexus.fees.base_fee = Quantity::from(2_u32);
    state_transaction.nexus.fees.per_byte_fee = Quantity::zero();
    state_transaction.nexus.fees.per_instruction_fee = Quantity::zero();
    state_transaction.nexus.fees.per_gas_unit_fee = Quantity::zero();
}

fn test_asset_balance(
    state_transaction: &StateTransaction<'_, '_>,
    asset_id: &AssetId,
) -> Quantity {
    state_transaction
        .world
        .assets()
        .get(asset_id)
        .map(|asset| asset.as_ref().clone())
        .unwrap_or_else(Quantity::zero)
}

fn assert_sponsor_usage_at(
    state_transaction: &StateTransaction<'_, '_>,
    executed_key: &StatePath,
    settled_key: &StatePath,
    executed: Quantity,
    settled: Quantity,
) {
    assert_eq!(
        fee_sponsor_vault_allocation_quantity_at(&state_transaction.world, executed_key)
            .expect("executed usage"),
        executed
    );
    assert_eq!(
        fee_sponsor_vault_allocation_quantity_at(&state_transaction.world, settled_key)
            .expect("settled usage"),
        settled
    );
}

fn assert_sponsor_lease_usage(
    state_transaction: &StateTransaction<'_, '_>,
    lease_id: &Hash,
    executed: Quantity,
    settled: Quantity,
) {
    let executed_key =
        fee_sponsor_vault_allocation_usage_state_key(lease_id).expect("executed usage key");
    let settled_key =
        fee_sponsor_vault_allocation_settled_usage_state_key(lease_id).expect("settled usage key");
    assert_sponsor_usage_at(
        state_transaction,
        &executed_key,
        &settled_key,
        executed,
        settled,
    );
}

fn charge_sponsored_pipeline_gas(
    state_transaction: &mut StateTransaction<'_, '_>,
    beneficiary: &AccountId,
    transaction: &SignedTransaction,
    settlement_source: u8,
    asset_definition_id: &AssetDefinitionId,
    program_id: &FeeSponsorProgramId,
) -> Result<(), ValidationFail> {
    super::Executor::charge_pipeline_gas_asset_fee(
        state_transaction,
        beneficiary,
        transaction,
        transaction.hash(),
        [settlement_source; Hash::LENGTH],
        &asset_definition_id.canonical_address(),
        2,
        Some(program_id),
    )
}

fn configure_direct_genesis_ivm_fee_fixture(
    state_transaction: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    fee_asset: &AssetDefinitionId,
) -> (AssetId, Quantity, Quantity) {
    configure_direct_nexus_fee_snapshot(state_transaction, fee_asset);

    let payer_asset_id = AssetId::new(fee_asset.clone(), authority.clone());
    let payer_before = test_asset_balance(state_transaction, &payer_asset_id);
    let supply_before = state_transaction
        .world
        .asset_definition(fee_asset)
        .expect("direct-fee asset definition")
        .total_quantity()
        .clone();
    (payer_asset_id, payer_before, supply_before)
}

#[cfg(feature = "zk-preverify")]
fn one_preverify_attachment(
    attachment: iroha_data_model::proof::ProofAttachment,
) -> iroha_data_model::proof::ProofAttachmentList {
    iroha_data_model::proof::ProofAttachmentList::try_from(vec![attachment])
        .expect("one attachment is a valid bounded proof list")
}

#[cfg(feature = "zk-preverify")]
fn preverify_test_transaction(
    chain_id: ChainId,
    attachments: iroha_data_model::proof::ProofAttachmentList,
) -> SignedTransaction {
    TransactionBuilder::new(
        chain_id,
        ALICE_ID.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::Instructions(Vec::new().into()))
    .with_attachments(attachments)
    .sign(ALICE_KEYPAIR.private_key())
}

#[test]
fn stateful_fee_admission_exempts_authenticated_genesis_with_missing_limit() {
    let (state, keypair, authority, _, _, fee_asset, _) = pipeline_fee_state_fixture();
    let transaction = signed_log_transaction(
        state.chain_id.clone(),
        &authority,
        &keypair,
        "genesis fee exemption",
    );
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    configure_direct_nexus_fee_snapshot(&mut state_transaction, &fee_asset);

    assert!(is_initial_genesis_context(&state_transaction));
    validate_transaction_fee_admission(&mut state_transaction, &transaction)
        .expect("authenticated genesis must bypass Nexus fee intent validation");
}

#[test]
fn transaction_execution_keeps_authenticated_genesis_fee_free() {
    let (state, keypair, authority, _, _, fee_asset, _) = pipeline_fee_state_fixture();
    let transaction = signed_log_transaction(
        state.chain_id.clone(),
        &authority,
        &keypair,
        "fee-free genesis execution",
    );
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    configure_direct_nexus_fee_snapshot(&mut state_transaction, &fee_asset);
    let mut ivm_cache = IvmCache::new();

    super::Executor::Initial
        .execute_transaction(
            &mut state_transaction,
            &authority,
            transaction,
            &mut ivm_cache,
        )
        .expect("authenticated genesis execution must not require Nexus fee limits");
}

#[test]
fn transaction_execution_keeps_authenticated_genesis_generic_ivm_fee_free() {
    let (state, keypair, authority, _, _, fee_asset, _) = pipeline_fee_state_fixture();
    let mut program = ivm::ProgramMetadata {
        max_cycles: 100,
        ..ivm::ProgramMetadata::default()
    }
    .encode();
    program.extend_from_slice(&ivm::encoding::wide::encode_halt().to_le_bytes());
    let transaction = TransactionBuilder::new(
        state.chain_id.clone(),
        authority.clone(),
        FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                fee_asset.clone(),
                Quantity::from(2_u32),
            )],
            core::num::NonZeroU64::new(1_000_000),
        ),
    )
    .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program)))
    .sign(keypair.private_key());
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    let (payer_asset_id, payer_before, supply_before) =
        configure_direct_genesis_ivm_fee_fixture(&mut state_transaction, &authority, &fee_asset);
    let mut ivm_cache = IvmCache::new();

    super::Executor::Initial
        .execute_transaction(
            &mut state_transaction,
            &authority,
            transaction,
            &mut ivm_cache,
        )
        .expect("authenticated genesis generic IVM execution must remain fee-free");

    assert_eq!(
        test_asset_balance(&state_transaction, &payer_asset_id),
        payer_before,
        "generic IVM genesis execution must not debit its payer"
    );
    assert_eq!(
        state_transaction
            .world
            .asset_definition(&fee_asset)
            .expect("direct-fee asset definition")
            .total_quantity(),
        &supply_before,
        "generic IVM genesis execution must not burn fee-asset supply"
    );
}

#[test]
fn transaction_execution_keeps_authenticated_genesis_prepared_contract_ivm_fee_free() {
    let (state, keypair, authority, _, _, fee_asset, _) = pipeline_fee_state_fixture();
    const ENTRYPOINT_PERMISSION: &str = "CanRunGenesisPreparedContract";
    let (program, _) = contract_program_with_entrypoint("run", Some(ENTRYPOINT_PERMISSION));
    let verified =
        ivm::verify_contract_artifact(&program).expect("verify prepared contract fixture");
    let code_hash = ivm::contract_code_hash(&program);
    let contract_address = ContractAddress::derive(
        iroha_data_model::account::address::chain_discriminant(),
        &authority,
        41,
        DataSpaceId::UNIVERSAL,
    )
    .expect("derive prepared contract address");
    let mut metadata = Metadata::default();
    metadata.insert(
        "contract_entrypoint".parse().expect("entrypoint key"),
        Json::new("run"),
    );
    metadata.insert(
        "contract_address".parse().expect("contract address key"),
        Json::new(contract_address.to_string()),
    );
    let transaction = TransactionBuilder::new(
        state.chain_id.clone(),
        authority.clone(),
        FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                fee_asset.clone(),
                Quantity::from(2_u32),
            )],
            core::num::NonZeroU64::new(1_000_000),
        ),
    )
    .with_metadata(metadata)
    .with_executable(Executable::Ivm(IvmBytecode::from_compiled(program.clone())))
    .sign(keypair.private_key());
    let mut block = state.block(BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    let (payer_asset_id, payer_before, supply_before) =
        configure_direct_genesis_ivm_fee_fixture(&mut state_transaction, &authority, &fee_asset);
    state_transaction.world.account_permissions.insert(
        authority.clone(),
        BTreeSet::from([Permission::new(
            ENTRYPOINT_PERMISSION.to_owned(),
            Json::new(()),
        )]),
    );
    let subject_binding =
        crate::smartcontracts::code::ContractSubjectBinding::new(&contract_address);
    state_transaction
        .world
        .contract_subject_addresses
        .insert(contract_address.subject_id(), contract_address.clone());
    state_transaction
        .world
        .contract_subject_bindings
        .insert(contract_address.clone(), subject_binding);
    state_transaction
        .world
        .contract_code
        .insert(code_hash, program);
    state_transaction
        .world
        .contract_manifests
        .insert(code_hash, verified.manifest.signed(&keypair));
    state_transaction
        .world
        .contract_instances
        .insert(contract_address, code_hash);
    let mut ivm_cache = IvmCache::new();

    super::Executor::Initial
        .execute_transaction(
            &mut state_transaction,
            &authority,
            transaction,
            &mut ivm_cache,
        )
        .expect("authenticated genesis prepared-contract IVM execution must remain fee-free");

    assert_eq!(
        test_asset_balance(&state_transaction, &payer_asset_id),
        payer_before,
        "prepared-contract IVM genesis execution must not debit its payer"
    );
    assert_eq!(
        state_transaction
            .world
            .asset_definition(&fee_asset)
            .expect("direct-fee asset definition")
            .total_quantity(),
        &supply_before,
        "prepared-contract IVM genesis execution must not burn fee-asset supply"
    );
}

#[test]
fn stateful_fee_admission_does_not_exempt_non_genesis_with_missing_limit() {
    let (state, keypair, authority, _, _, fee_asset, _) = pipeline_fee_state_fixture();
    let transaction = signed_log_transaction(
        state.chain_id.clone(),
        &authority,
        &keypair,
        "non-genesis fee validation",
    );
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    configure_direct_nexus_fee_snapshot(&mut state_transaction, &fee_asset);

    assert!(!is_initial_genesis_context(&state_transaction));
    let error = validate_transaction_fee_admission(&mut state_transaction, &transaction)
        .expect_err("non-genesis must validate its signed Nexus fee limit");
    assert!(matches!(
        error,
        ValidationFail::NotPermitted(reason)
            if reason.contains("signed fee intent is missing Nexus charge limit")
    ));
}

#[test]
fn stateful_fee_admission_rejects_understated_authority_limit_before_effects() {
    let (state, keypair, authority, tech_account, _, gas_asset, _) = pipeline_fee_state_fixture();
    let effect_parameter_id: CustomParameterId = "fee_admission_business_effect"
        .parse()
        .expect("effect parameter id");
    let instructions = vec![InstructionBox::from(
        iroha_data_model::isi::SetParameter::new(iroha_data_model::parameter::Parameter::Custom(
            CustomParameter::new(effect_parameter_id.clone(), Json::new(1_u32)),
        )),
    )];
    assert!(isi_gas::meter_instructions(&instructions) > 0);
    let transaction = TransactionBuilder::new(
        state.chain_id.clone(),
        authority.clone(),
        FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::PipelineGas,
                gas_asset.clone(),
                Quantity::from(1_u32),
            )],
            None,
        ),
    )
    .with_instructions(instructions)
    .sign(keypair.private_key());
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    configure_pipeline_fee_snapshot(&mut state_transaction, &tech_account, &gas_asset, 2);

    let error = validate_transaction_fee_admission(&mut state_transaction, &transaction)
        .expect_err("an understated signed limit must fail stateful admission");

    assert!(matches!(
        error,
        ValidationFail::NotPermitted(reason)
            if reason.contains("exceeds signed maximum")
    ));
    assert!(
        state_transaction
            .world
            .parameters
            .get()
            .custom()
            .get(&effect_parameter_id)
            .is_none(),
        "fee rejection must precede transaction business effects"
    );
    assert_eq!(
        state_transaction
            .world
            .assets()
            .get(&AssetId::new(gas_asset.clone(), authority))
            .expect("authority gas balance")
            .as_ref(),
        &Quantity::from(1_000_000_u32),
        "fee admission must not debit the authority"
    );
    assert!(
        state_transaction
            .world
            .assets()
            .get(&AssetId::new(gas_asset, tech_account))
            .is_none(),
        "fee admission must not credit the fee destination"
    );
}

#[test]
fn pipeline_fee_charge_defensively_rejects_understated_authority_limit() {
    let (state, keypair, authority, tech_account, _, gas_asset, _) = pipeline_fee_state_fixture();
    let transaction = TransactionBuilder::new(
        state.chain_id.clone(),
        authority.clone(),
        FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::PipelineGas,
                gas_asset.clone(),
                Quantity::from(1_u32),
            )],
            None,
        ),
    )
    .with_instructions([Log::new(Level::INFO, "bounded".to_owned())])
    .sign(keypair.private_key());
    let tx_hash = transaction.hash();
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    configure_pipeline_fee_snapshot(&mut state_transaction, &tech_account, &gas_asset, 2);

    let error = super::Executor::charge_pipeline_gas_asset_fee(
        &mut state_transaction,
        &authority,
        &transaction,
        tx_hash,
        [7; Hash::LENGTH],
        &gas_asset.canonical_address(),
        1,
        None,
    )
    .expect_err("actual authority charge must be checked against the signed limit");

    assert!(matches!(
        error,
        ValidationFail::NotPermitted(reason)
            if reason.contains("exceeds signed maximum")
    ));
    assert_eq!(
        state_transaction
            .world
            .assets()
            .get(&AssetId::new(gas_asset.clone(), authority))
            .expect("authority gas balance")
            .as_ref(),
        &Quantity::from(1_000_000_u32)
    );
    assert!(
        state_transaction
            .world
            .assets()
            .get(&AssetId::new(gas_asset, tech_account))
            .is_none()
    );
}

#[test]
fn sponsored_pipeline_gas_consumes_and_settles_lane_spend_lease() {
    let (
        state,
        transaction,
        beneficiary,
        custody,
        tech_account,
        asset_definition_id,
        program_id,
        lease_id,
    ) = sponsored_pipeline_fee_fixture(Some(Quantity::from(10_u32)));
    let mut block = state.block(BlockHeader::new(nonzero!(10_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    configure_sponsored_pipeline_fee_transaction(
        &mut state_transaction,
        &custody,
        &tech_account,
        &asset_definition_id,
        iroha_config::parameters::actual::NexusFeeSettlementMode::LaneRelayBurn,
    );

    charge_sponsored_pipeline_gas(
        &mut state_transaction,
        &beneficiary,
        &transaction,
        9,
        &asset_definition_id,
        &program_id,
    )
    .expect("sponsored PipelineGas charge has exact lane spend capacity");

    assert_sponsor_lease_usage(
        &state_transaction,
        &lease_id,
        Quantity::from(2_u32),
        Quantity::from(2_u32),
    );
    let vault_key = FeeSponsorVaultKey {
        program_id,
        asset_definition_id: asset_definition_id.clone(),
    };
    assert_eq!(
        state_transaction
            .world
            .fee_sponsor_vaults
            .get(&vault_key)
            .expect("sponsor vault")
            .balance,
        Quantity::from(8_u32)
    );
    assert_eq!(
        state_transaction
            .world
            .assets()
            .get(&AssetId::new(asset_definition_id.clone(), custody))
            .expect("custody balance")
            .as_ref(),
        &Quantity::from(8_u32)
    );
    assert_eq!(
        state_transaction
            .world
            .assets()
            .get(&AssetId::new(asset_definition_id, tech_account))
            .expect("technical-account balance")
            .as_ref(),
        &Quantity::from(2_u32)
    );
}

#[test]
fn sponsored_pipeline_gas_direct_mode_does_not_require_or_consume_lease() {
    let (
        state,
        transaction,
        beneficiary,
        custody,
        tech_account,
        asset_definition_id,
        program_id,
        lease_id,
    ) = sponsored_pipeline_fee_fixture(None);
    let mut block = state.block(BlockHeader::new(nonzero!(10_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    configure_sponsored_pipeline_fee_transaction(
        &mut state_transaction,
        &custody,
        &tech_account,
        &asset_definition_id,
        iroha_config::parameters::actual::NexusFeeSettlementMode::Direct,
    );

    charge_sponsored_pipeline_gas(
        &mut state_transaction,
        &beneficiary,
        &transaction,
        10,
        &asset_definition_id,
        &program_id,
    )
    .expect("direct-settled sponsored PipelineGas does not require a spend lease");

    assert_sponsor_lease_usage(
        &state_transaction,
        &lease_id,
        Quantity::zero(),
        Quantity::zero(),
    );
}

#[test]
fn sponsored_pipeline_gas_insufficient_lease_fails_before_debit_or_transfer() {
    let (
        state,
        transaction,
        beneficiary,
        custody,
        tech_account,
        asset_definition_id,
        program_id,
        lease_id,
    ) = sponsored_pipeline_fee_fixture(Some(Quantity::from(1_u32)));
    let mut block = state.block(BlockHeader::new(nonzero!(10_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    configure_sponsored_pipeline_fee_transaction(
        &mut state_transaction,
        &custody,
        &tech_account,
        &asset_definition_id,
        iroha_config::parameters::actual::NexusFeeSettlementMode::LaneRelayBurn,
    );

    let error = charge_sponsored_pipeline_gas(
        &mut state_transaction,
        &beneficiary,
        &transaction,
        11,
        &asset_definition_id,
        &program_id,
    )
    .expect_err("insufficient spend lease must reject the PipelineGas charge");

    assert!(matches!(error, ValidationFail::NotPermitted(_)));
    let vault_key = FeeSponsorVaultKey {
        program_id,
        asset_definition_id: asset_definition_id.clone(),
    };
    assert_eq!(
        state_transaction
            .world
            .fee_sponsor_vaults
            .get(&vault_key)
            .expect("sponsor vault")
            .balance,
        Quantity::from(10_u32)
    );
    assert_eq!(
        state_transaction
            .world
            .assets()
            .get(&AssetId::new(asset_definition_id.clone(), custody))
            .expect("custody balance")
            .as_ref(),
        &Quantity::from(10_u32)
    );
    assert!(
        state_transaction
            .world
            .assets()
            .get(&AssetId::new(asset_definition_id.clone(), tech_account))
            .is_none()
    );
    assert_sponsor_lease_usage(
        &state_transaction,
        &lease_id,
        Quantity::zero(),
        Quantity::zero(),
    );
}

#[test]
fn sponsor_resolution_predicts_scheduled_revision_only_after_old_leases_drain() {
    let (
        state,
        transaction,
        beneficiary,
        custody,
        tech_account,
        asset_definition_id,
        program_id,
        _,
    ) = sponsored_pipeline_fee_fixture(Some(Quantity::from(10_u32)));
    let mut block = state.block(BlockHeader::new(nonzero!(10_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    configure_sponsored_pipeline_fee_transaction(
        &mut state_transaction,
        &custody,
        &tech_account,
        &asset_definition_id,
        iroha_config::parameters::actual::NexusFeeSettlementMode::LaneRelayBurn,
    );
    let revision_one = state_transaction
        .world
        .fee_sponsor_program_revisions
        .get(&FeeSponsorProgramRevisionKey::new(program_id.clone(), 1))
        .cloned()
        .expect("revision one");
    let mut revision_two = revision_one;
    revision_two.revision = 2;
    state_transaction
        .world
        .fee_sponsor_program_revisions
        .insert(
            FeeSponsorProgramRevisionKey::new(program_id.clone(), 2),
            revision_two,
        );
    let mut program = state_transaction
        .world
        .fee_sponsor_programs
        .get(&program_id)
        .cloned()
        .expect("sponsor program");
    program.staged_revision = Some(2);
    program.scheduled_activation = Some(iroha_data_model::nexus::FeeSponsorProgramActivation {
        revision: 2,
        activate_at_height: 10,
    });
    state_transaction
        .world
        .fee_sponsor_programs
        .insert(program_id.clone(), program);

    let current = resolve_fee_sponsor_program(
        &state_transaction.world,
        &state_transaction.nexus,
        &program_id,
        1,
        &beneficiary,
        transaction.payload(),
        Some(DataSpaceId::UNIVERSAL),
        10,
    )
    .expect("old revision stays effective while its lease is live");
    assert_eq!(current.revision.revision, 1);
    let early_error = resolve_fee_sponsor_program(
        &state_transaction.world,
        &state_transaction.nexus,
        &program_id,
        2,
        &beneficiary,
        transaction.payload(),
        Some(DataSpaceId::UNIVERSAL),
        10,
    )
    .expect_err("scheduled revision must not be predicted before old leases drain");
    assert_eq!(early_error.code(), FeeRejectionCode::RevisionNotActive);

    let drained = resolve_fee_sponsor_program(
        &state_transaction.world,
        &state_transaction.nexus,
        &program_id,
        2,
        &beneficiary,
        transaction.payload(),
        Some(DataSpaceId::UNIVERSAL),
        21,
    )
    .expect("scheduled revision becomes effective after the old lease expiry");
    assert_eq!(drained.revision.revision, 2);
}

#[test]
fn overlay_fee_uses_pre_effect_gas_policy_snapshot() {
    let (state, keypair, authority, initial_tech, updated_tech, gas_asset, alternate_asset) =
        pipeline_fee_state_fixture();
    let gas_asset_address = gas_asset.canonical_address();
    let alternate_asset_address = alternate_asset.canonical_address();
    let governed_rates = Json::from_str_norito(&format!(
        concat!(
            r#"[{{"asset":"{gas_asset}","units_per_gas":9,"twap_local_per_xor":"1","liquidity_profile":"tier1","volatility_class":"stable"}},"#,
            r#"{{"asset":"{alternate_asset}","units_per_gas":1,"twap_local_per_xor":"1","liquidity_profile":"tier1","volatility_class":"stable"}}]"#
        ),
        gas_asset = gas_asset_address,
        alternate_asset = alternate_asset_address,
    ))
    .expect("valid governed gas rates");
    let parameter_instruction = |id: &str, payload: Json| {
        InstructionBox::from(iroha_data_model::isi::SetParameter::new(
            iroha_data_model::parameter::Parameter::Custom(CustomParameter::new(
                id.parse().expect("governed gas parameter id"),
                payload,
            )),
        ))
    };
    let instructions = vec![
        parameter_instruction(
            "ivm_gas_tech_account_id",
            Json::new(updated_tech.to_string()),
        ),
        parameter_instruction(
            "ivm_gas_accepted_assets",
            Json::new(vec![gas_asset_address.clone(), alternate_asset_address]),
        ),
        parameter_instruction("ivm_gas_units_per_gas", governed_rates),
    ];
    let gas_used = isi_gas::meter_instructions(&instructions);
    assert!(gas_used > 0);
    let expected_fee = Quantity::from(u128::from(gas_used));
    let transaction = TransactionBuilder::new(
        state.chain_id.clone(),
        authority.clone(),
        FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::PipelineGas,
                gas_asset.clone(),
                expected_fee.clone(),
            )],
            None,
        ),
    )
    .with_instructions(instructions.clone())
    .sign(keypair.private_key());
    let overlay = crate::pipeline::overlay::TxOverlay::from_instructions(instructions);
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    configure_pipeline_fee_snapshot(&mut state_transaction, &initial_tech, &gas_asset, 1);
    state_transaction.tx_call_hash = Some(Hash::from(transaction.hash_as_entrypoint()));
    state_transaction.current_tx_hash = Some(transaction.hash());

    validate_transaction_fee_admission(&mut state_transaction, &transaction)
        .expect("pre-effect policy accepts its exact signed limit");
    overlay
        .apply_with_chunk(
            &mut state_transaction,
            &authority,
            overlay.instruction_count(),
        )
        .expect("apply governed gas parameter effects");
    charge_fees_for_applied_overlay(&mut state_transaction, &authority, &transaction, &overlay)
        .expect("settle against the pre-effect gas policy snapshot");

    assert_eq!(
        state_transaction.pipeline.gas.tech_account_id,
        initial_tech.to_string()
    );
    assert_eq!(
        state_transaction.pipeline.gas.accepted_assets,
        vec![gas_asset_address]
    );
    assert_eq!(
        state_transaction.pipeline.gas.units_per_gas[0].units_per_gas,
        1
    );
    assert_eq!(
        state_transaction
            .world
            .assets()
            .get(&AssetId::new(gas_asset.clone(), initial_tech))
            .expect("pre-effect fee destination balance")
            .as_ref(),
        &expected_fee
    );
    assert!(
        state_transaction
            .world
            .assets()
            .get(&AssetId::new(gas_asset.clone(), updated_tech))
            .is_none(),
        "the transaction must not redirect its own fee"
    );
    let expected_authority_balance = Quantity::from(1_000_000_u32)
        .checked_sub(&expected_fee)
        .expect("fixture balance covers fee");
    assert_eq!(
        state_transaction
            .world
            .assets()
            .get(&AssetId::new(gas_asset, authority))
            .expect("authority gas balance")
            .as_ref(),
        &expected_authority_balance
    );
}

#[test]
fn governed_gas_rate_refresh_rejects_malformed_strings_without_partial_update() {
    for (label, twap, liquidity, volatility, expected_error) in [
        (
            "twap",
            "not-a-number",
            "tier1",
            "stable",
            "twap `not-a-number`",
        ),
        (
            "liquidity",
            "1",
            "not-a-tier",
            "stable",
            "liquidity `not-a-tier`",
        ),
        (
            "volatility",
            "1",
            "tier1",
            "not-a-class",
            "volatility `not-a-class`",
        ),
    ] {
        let (state, _, _, tech_account, _, gas_asset, _) = pipeline_fee_state_fixture();
        let gas_asset_address = gas_asset.canonical_address();
        let payload = Json::from_str_norito(&format!(
            concat!(
                r#"[{{"asset":"{asset}","units_per_gas":9,"twap_local_per_xor":"{twap}","#,
                r#""liquidity_profile":"{liquidity}","volatility_class":"{volatility}"}}]"#
            ),
            asset = gas_asset_address,
            twap = twap,
            liquidity = liquidity,
            volatility = volatility,
        ))
        .expect("well-formed gas-rate JSON");
        let parameter_id: CustomParameterId = "ivm_gas_units_per_gas"
            .parse()
            .expect("gas rate parameter id");
        let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
        let mut state_transaction = block.transaction();
        configure_pipeline_fee_snapshot(&mut state_transaction, &tech_account, &gas_asset, 1);
        state_transaction.world.parameters.get_mut().set_parameter(
            iroha_data_model::parameter::Parameter::Custom(CustomParameter::new(
                parameter_id,
                payload,
            )),
        );

        let error = super::Executor::refresh_gas_from_parameters(&mut state_transaction)
            .expect_err("malformed governed rate must fail closed");

        assert!(
            matches!(
                error,
                ValidationFail::InternalError(reason)
                    if reason.contains(expected_error)
            ),
            "unexpected {label} refresh error"
        );
        assert_eq!(
            state_transaction.pipeline.gas.tech_account_id,
            tech_account.to_string()
        );
        assert_eq!(
            state_transaction.pipeline.gas.accepted_assets,
            vec![gas_asset_address.clone()]
        );
        assert_eq!(state_transaction.pipeline.gas.units_per_gas.len(), 1);
        assert_eq!(
            state_transaction.pipeline.gas.units_per_gas[0].asset,
            gas_asset_address
        );
        assert_eq!(
            state_transaction.pipeline.gas.units_per_gas[0].units_per_gas,
            1
        );
    }
}

#[test]
fn pipeline_gas_asset_charge_is_disabled_when_nexus_gas_fee_is_active() {
    let mut nexus_fees = NexusFees::default();
    let gas_asset = Some("xor#universal".to_owned());

    nexus_fees.per_gas_unit_fee = Quantity::zero();
    assert!(should_charge_pipeline_gas_asset(
        false,
        true,
        &nexus_fees,
        &gas_asset
    ));

    nexus_fees.per_gas_unit_fee = "0.001".parse().expect("valid gas fee");
    assert!(!should_charge_pipeline_gas_asset(
        false,
        true,
        &nexus_fees,
        &gas_asset
    ));
    assert!(should_charge_pipeline_gas_asset(
        false,
        false,
        &nexus_fees,
        &gas_asset
    ));

    assert!(!should_charge_pipeline_gas_asset(
        true,
        true,
        &nexus_fees,
        &gas_asset
    ));
    assert!(!should_charge_pipeline_gas_asset(
        false,
        false,
        &nexus_fees,
        &None
    ));
}

fn multi_component_fee_quote_fixture() -> (
    World,
    iroha_config::parameters::actual::Nexus,
    Pipeline,
    TransactionPayload,
) {
    let (authority, _) = gen_account_in("fee_quote");
    let (sink, _) = gen_account_in("fee_quote");
    let domain_id = DomainId::try_new("fee_quote", "universal").expect("fee quote domain");
    let nexus_asset = AssetDefinitionId::new(
        domain_id.clone(),
        "nexus".parse().expect("nexus asset name"),
    );
    let gas_asset =
        AssetDefinitionId::new(domain_id.clone(), "gas".parse().expect("gas asset name"));
    let mut world = World::with_assets(
        [Domain::new(domain_id).build(&authority)],
        [
            Account::new(authority.clone()).build(&authority),
            Account::new(sink.clone()).build(&sink),
        ],
        [
            AssetDefinition::numeric(nexus_asset.clone())
                .with_name("nexus".to_owned())
                .build(&authority),
            AssetDefinition::numeric(gas_asset.clone())
                .with_name("gas".to_owned())
                .build(&authority),
        ],
        [
            Asset::new(
                AssetId::new(nexus_asset.clone(), authority.clone()),
                Quantity::from(1_000_000_u32),
            ),
            Asset::new(
                AssetId::new(gas_asset.clone(), authority.clone()),
                Quantity::from(1_000_000_u32),
            ),
        ],
        [],
    );
    seed_test_asset_supply(&mut world, &nexus_asset);
    seed_test_asset_supply(&mut world, &gas_asset);

    let mut nexus = iroha_config::parameters::actual::Nexus::default();
    nexus.enabled = true;
    nexus.fees.base_fee = Quantity::from(2_u32);
    nexus.fees.per_byte_fee = Quantity::zero();
    nexus.fees.per_instruction_fee = Quantity::zero();
    nexus.fees.per_gas_unit_fee = Quantity::zero();
    nexus.fees.fee_asset_id = nexus_asset.canonical_address();
    nexus.fees.fee_sink_account_id = sink.to_string();

    let mut pipeline = Pipeline::default();
    pipeline.gas.accepted_assets = vec![gas_asset.canonical_address()];
    pipeline.gas.units_per_gas = vec![iroha_config::parameters::actual::GasRate {
        asset: gas_asset.canonical_address(),
        units_per_gas: 3,
        twap_local_per_xor: Numeric::from(1_u32),
        liquidity: GasLiquidity::Tier1,
        volatility: GasVolatility::Stable,
    }];

    let payload = TransactionBuilder::new(
        ChainId::from("fee-quote"),
        authority,
        iroha_data_model::transaction::FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_instructions([Log::new(Level::INFO, "quoted".to_owned())])
    .into_payload()
    .expect("canonical unsigned payload");
    (world, nexus, pipeline, payload)
}

fn assert_receipt_mode_fee_exempt_draft(
    world: World,
    nexus: &iroha_config::parameters::actual::Nexus,
    pipeline: &Pipeline,
    mut payload: TransactionPayload,
) {
    let authority = payload.authority.clone();
    let world = world.block();
    let draft = quote_nexus_fee_admission_draft(
        &world,
        nexus,
        pipeline,
        &payload,
        0,
        1,
        Some(DataSpaceId::UNIVERSAL),
    )
    .expect("fee-exempt draft must bypass receipt-mode payer requirements");

    assert!(draft.quote.charges.is_empty());
    assert!(draft.quote.capacities.is_empty());
    assert!(draft.quote.authority_balances.is_empty());
    assert!(draft.quote.authority_charge_assets.is_empty());
    assert!(draft.quote.relay_leases.is_empty());
    assert_eq!(draft.quote.program_revision, None);
    assert_eq!(draft.quote.debit_source, FeeDebitSource::Account(authority));
    assert_eq!(
        draft.recommended_intent,
        FeePaymentIntent::authority(Vec::new(), None)
    );

    payload.fee_payment = draft.recommended_intent.clone();
    let strict = quote_nexus_fee_admission_payload(
        &world,
        nexus,
        pipeline,
        &payload,
        0,
        1,
        Some(DataSpaceId::UNIVERSAL),
    )
    .expect("the recommended empty intent must pass strict quoting");
    assert_eq!(strict, draft.quote);
}

#[test]
fn protocol_fee_exempt_draft_returns_zero_quote_in_receipt_mode() {
    let (world, mut nexus, pipeline, mut payload) = multi_component_fee_quote_fixture();
    let fee_asset = AssetDefinitionId::parse_address_literal(&nexus.fees.fee_asset_id)
        .expect("fixture fee asset address");
    payload.fee_payment = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            fee_asset.clone(),
            Quantity::from(9_u32),
        )],
        None,
    );
    payload.instructions = vec![InstructionBox::from(
        iroha_data_model::isi::nexus::RegisterVerifiedFeeSponsorVaultAllocation {
            program_id: FeeSponsorProgramId::new(
                payload.authority.clone(),
                "quote_exempt".parse().expect("program name"),
            ),
            program_revision: 1,
            asset_definition_id: fee_asset,
            verified_allocation: Quantity::from(1_u32),
            source_dataspace_id: DataSpaceId::UNIVERSAL,
            source_height: 1,
            source_state_root: Hash::new(b"quote-source"),
            expires_at_height: 2,
            lease_id: Hash::new(b"quote-lease"),
            manifest_root: [1; 32],
            proof_blob: iroha_data_model::nexus::ProofBlob {
                payload: vec![1],
                expiry_slot: None,
            },
        },
    )]
    .into();
    nexus.fees.settlement_mode =
        iroha_config::parameters::actual::NexusFeeSettlementMode::LaneRelayBurn;

    assert_receipt_mode_fee_exempt_draft(world, &nexus, &pipeline, payload);
}

#[test]
fn successful_claim_fee_exempt_draft_returns_zero_quote_in_receipt_mode() {
    let (world, mut nexus, pipeline, mut payload) = multi_component_fee_quote_fixture();
    let fee_asset = AssetDefinitionId::parse_address_literal(&nexus.fees.fee_asset_id)
        .expect("fixture fee asset address");
    payload.fee_payment = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::Nexus,
            fee_asset.clone(),
            Quantity::from(9_u32),
        )],
        None,
    );
    let authority_literal = payload.authority.to_string();
    nexus.fees.successful_claim_fee_exempt_authorities = vec![authority_literal.clone()];
    nexus.fees.settlement_mode =
        iroha_config::parameters::actual::NexusFeeSettlementMode::LaneRelayBurn;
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

    assert_receipt_mode_fee_exempt_draft(world, &nexus, &pipeline, payload);
}

#[test]
fn fee_quote_discovers_pipeline_gas_and_matches_strict_signed_payload_quote() {
    let (world, nexus, pipeline, mut payload) = multi_component_fee_quote_fixture();
    let world = world.block();
    let draft = quote_nexus_fee_admission_draft(
        &world,
        &nexus,
        &pipeline,
        &payload,
        0,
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
        &payload,
        0,
        1,
        Some(DataSpaceId::UNIVERSAL),
    )
    .expect("strict quote for exact recommended intent");
    assert_eq!(strict, draft.quote);
    assert_eq!(strict.authority_balances.len(), 2);
    assert_eq!(strict.authority_charge_assets.len(), 2);
}

#[test]
fn receipt_settled_quote_rejects_authority_payer_with_sponsor_remediation() {
    let (world, mut nexus, pipeline, payload) = multi_component_fee_quote_fixture();
    nexus.fees.settlement_mode =
        iroha_config::parameters::actual::NexusFeeSettlementMode::LaneRelayBurn;
    let world = world.block();

    let error = quote_nexus_fee_admission_draft(
        &world,
        &nexus,
        &pipeline,
        &payload,
        0,
        1,
        Some(DataSpaceId::UNIVERSAL),
    )
    .expect_err("receipt-settled quotes must require an exact sponsor program");

    assert_eq!(error.code(), FeeRejectionCode::RelayCapacityUnavailable);
    assert!(error.reason().contains("active fee sponsor program"));
    assert!(error.reason().contains("exact active revision"));
}

fn single_authority_fee_state(
    authority: &AccountId,
    domain_name: &str,
) -> (State, AssetDefinitionId) {
    let domain_id = DomainId::try_new(domain_name, "universal").expect("fee domain id");
    let fee_asset =
        AssetDefinitionId::new(domain_id.clone(), "xor".parse().expect("fee asset name"));
    let mut world = World::with_assets(
        [Domain::new(domain_id).build(authority)],
        [Account::new(authority.clone()).build(authority)],
        [AssetDefinition::numeric(fee_asset.clone())
            .with_name("fee XOR".to_owned())
            .build(authority)],
        [Asset::new(
            AssetId::new(fee_asset.clone(), authority.clone()),
            Quantity::from(100_u32),
        )],
        [],
    );
    seed_test_asset_supply(&mut world, &fee_asset);
    (state_for_executor_testing(world), fee_asset)
}

#[test]
fn receipt_settled_execution_rejects_authority_before_recording_receipt() {
    let authority = ALICE_ID.clone();
    let (state, fee_asset) = single_authority_fee_state(&authority, "receipt_execution");
    let transaction = signed_log_transaction(
        state.chain_id.clone(),
        &authority,
        &ALICE_KEYPAIR,
        "receipt guard",
    );
    let tx_hash = transaction.hash();
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_tx = block.transaction();
    state_tx.nexus.enabled = true;
    state_tx.nexus.fees.settlement_mode =
        iroha_config::parameters::actual::NexusFeeSettlementMode::LaneRelayBurn;
    state_tx.nexus.fees.fee_asset_id = fee_asset.canonical_address();
    state_tx.nexus.fees.base_fee = Quantity::from(1_u32);
    state_tx.nexus.fees.per_byte_fee = Quantity::zero();
    state_tx.nexus.fees.per_instruction_fee = Quantity::zero();
    state_tx.nexus.fees.per_gas_unit_fee = Quantity::zero();

    let error = super::Executor::charge_nexus_fees(
        &mut state_tx,
        &authority,
        &transaction,
        tx_hash,
        None,
        1,
        1,
        0,
    )
    .expect_err("execution must defensively reject an authority-paid receipt");

    assert!(matches!(
        error,
        ValidationFail::NotPermitted(reason)
            if reason.contains("active fee sponsor program")
                && reason.contains("exact active revision")
    ));
    assert!(
        state_tx.drain_nexus_fee_records().is_empty(),
        "the sponsor-only guard must run before receipt recording"
    );
    assert_eq!(
        state_tx
            .world
            .assets()
            .get(&AssetId::new(fee_asset, authority))
            .expect("authority fee balance")
            .as_ref(),
        &Quantity::from(100_u32),
        "the rejected receipt path must not debit public XOR locally"
    );
}

#[test]
fn nexus_fee_charge_defensively_rejects_understated_authority_limit() {
    let (authority, keypair) = gen_account_in("nexus_actual_bound");
    let (state, fee_asset) = single_authority_fee_state(&authority, "nexus_actual_bound");
    let transaction = TransactionBuilder::new(
        state.chain_id.clone(),
        authority.clone(),
        FeePaymentIntent::authority(
            vec![FeeChargeLimit::new(
                FeeChargeKind::Nexus,
                fee_asset.clone(),
                Quantity::from(1_u32),
            )],
            None,
        ),
    )
    .with_instructions([Log::new(Level::INFO, "bounded Nexus fee".to_owned())])
    .sign(keypair.private_key());
    let tx_hash = transaction.hash();
    let mut block = state.block(BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    state_transaction.nexus.enabled = true;
    state_transaction.nexus.fees.fee_asset_id = fee_asset.canonical_address();
    state_transaction.nexus.fees.base_fee = Quantity::from(2_u32);
    state_transaction.nexus.fees.per_byte_fee = Quantity::zero();
    state_transaction.nexus.fees.per_instruction_fee = Quantity::zero();
    state_transaction.nexus.fees.per_gas_unit_fee = Quantity::zero();

    let error = super::Executor::charge_nexus_fees(
        &mut state_transaction,
        &authority,
        &transaction,
        tx_hash,
        None,
        1,
        1,
        0,
    )
    .expect_err("actual Nexus charge must be checked against the signed limit");

    assert!(matches!(
        error,
        ValidationFail::NotPermitted(reason)
            if reason.contains("exceeds signed maximum")
    ));
    assert_eq!(
        state_transaction
            .world
            .assets()
            .get(&AssetId::new(fee_asset, authority))
            .expect("authority fee balance")
            .as_ref(),
        &Quantity::from(100_u32)
    );
}

#[test]
fn fee_quote_configuration_failure_has_stable_rejection_code() {
    let (world, nexus, mut pipeline, payload) = multi_component_fee_quote_fixture();
    let world = world.block();
    pipeline.gas.units_per_gas.clear();
    let err = quote_nexus_fee_admission_draft(
        &world,
        &nexus,
        &pipeline,
        &payload,
        0,
        1,
        Some(DataSpaceId::UNIVERSAL),
    )
    .expect_err("missing conversion rate must reject the quote");
    assert_eq!(err.code(), FeeRejectionCode::InvalidProgramConfiguration);
}

#[test]
fn sponsor_capacity_rejects_dataspace_scoped_fee_assets() {
    let (sponsor, _) = gen_account_in("sponsor_scope");
    let domain_id = DomainId::try_new("sponsor_scope", "universal").expect("sponsor scope domain");
    let asset_definition_id = AssetDefinitionId::new(
        domain_id.clone(),
        "fee".parse().expect("sponsor fee asset name"),
    );
    let world = World::with_assets(
        [Domain::new(domain_id).build(&sponsor)],
        [Account::new(sponsor.clone()).build(&sponsor)],
        [AssetDefinition::numeric(asset_definition_id.clone())
            .with_name("scoped fee".to_owned())
            .with_balance_scope_policy(AssetBalancePolicy::DataspaceRestricted)
            .build(&sponsor)],
        [],
        [],
    );
    let program_id = FeeSponsorProgramId::new(
        sponsor.clone(),
        "scoped_fee".parse().expect("sponsor program name"),
    );
    let resolved = ResolvedSponsorProgram {
        id: program_id.clone(),
        revision: FeeSponsorProgramRevision {
            program_id,
            revision: 1,
            eligibility: FeeSponsorEligibility::EnrolledOnly,
            rules: Vec::new(),
            asset_budgets: vec![iroha_data_model::nexus::FeeSponsorAssetBudget {
                asset_definition_id: asset_definition_id.clone(),
                per_transaction: Quantity::from(10_u32),
                per_block: Quantity::from(10_u32),
                per_program_epoch: Quantity::from(10_u32),
                per_beneficiary_epoch: Quantity::from(10_u32),
                reserve_floor: Quantity::zero(),
                epoch_length_blocks: nonzero!(1_u64),
            }],
        },
    };
    let charge = FeeChargeBound {
        kind: FeeChargeKind::PipelineGas,
        asset_definition_id,
        max_bound: Quantity::from(1_u32),
    };
    let world = world.block();

    let error = evaluate_fee_sponsor_capacity(&world, &resolved, &sponsor, 1, &[charge])
        .expect_err("sponsor accounting must reject dataspace-scoped fee assets");

    assert_eq!(error.code(), FeeRejectionCode::InvalidProgramConfiguration);
    assert!(error.reason().contains("Global balance scope"));
}

fn relay_allocation_fixture(
    program_id: FeeSponsorProgramId,
    program_revision: u64,
    asset_definition_id: AssetDefinitionId,
    verified_allocation: Quantity,
    source_dataspace_id: DataSpaceId,
    expires_at_height: u64,
    lease_id: Hash,
) -> VerifiedFeeSponsorVaultAllocation {
    VerifiedFeeSponsorVaultAllocation::new(
        program_id,
        program_revision,
        asset_definition_id,
        verified_allocation,
        source_dataspace_id,
        2,
        Hash::new(b"relay-allocation-source-state"),
        expires_at_height,
        lease_id,
        Hash::new(b"relay-allocation-proof"),
        *Hash::new(b"relay-allocation-statement").as_ref(),
        Hash::new(b"relay-allocation-proof-digest"),
        3,
        *Hash::new(b"relay-allocation-manifest").as_ref(),
        iroha_data_model::nexus::AxtFastpqBinding {
            parameter: "fastpq-lane-balanced".to_owned(),
            source_dsid: source_dataspace_id.as_u64(),
            source_dataspace: format!("dataspace-{}", source_dataspace_id.as_u64()),
            source_receipt_id: "relay-allocation-receipt".to_owned(),
            source_tx_commitment: "aa".repeat(32),
            claim_type: "fee_sponsor_vault_allocation".to_owned(),
            claim_digest: "bb".repeat(32),
            witness_commitment: "cc".repeat(32),
            policy_commitment: "dd".repeat(32),
            verified_effect_type: "fee_sponsor_vault_allocation".to_owned(),
            corridor: "fee-sponsor".to_owned(),
            verifier_id: "fastpq".to_owned(),
            verifier_version: "v1".to_owned(),
            target_dsids: vec![DataSpaceId::UNIVERSAL.as_u64()],
            effect_binding: None,
        },
    )
}

fn insert_relay_allocation(world: &mut World, record: &VerifiedFeeSponsorVaultAllocation) {
    let key: StatePath = VerifiedFeeSponsorVaultAllocation::state_key_for(
        &record.program_id,
        &record.asset_definition_id,
        &record.lease_id,
    )
    .parse()
    .expect("canonical relay allocation key");
    let json = Json::try_new(record.clone()).expect("encode relay allocation JSON");
    let payload = norito::to_bytes(&json).expect("encode relay allocation state");
    world
        .smart_contract_state_mut_for_testing()
        .insert(key, payload);
}

#[test]
fn sponsor_relay_lease_selection_is_exact_canonical_and_capacity_aware() {
    let program_id = FeeSponsorProgramId::new(
        checked_account_id(),
        "relay-program".parse().expect("program name"),
    );
    let asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("relay", "universal").expect("relay domain"),
        "xor".parse().expect("asset name"),
    );
    let dataspace_id = DataSpaceId::new(17);
    let lease_a = Hash::new(b"relay-lease-a");
    let lease_b = Hash::new(b"relay-lease-b");
    let matching_a = relay_allocation_fixture(
        program_id.clone(),
        4,
        asset_definition_id.clone(),
        Quantity::from(10_u32),
        dataspace_id,
        20,
        lease_a,
    );
    let matching_b = relay_allocation_fixture(
        program_id.clone(),
        4,
        asset_definition_id.clone(),
        Quantity::from(10_u32),
        dataspace_id,
        20,
        lease_b,
    );
    let wrong_revision = relay_allocation_fixture(
        program_id.clone(),
        3,
        asset_definition_id.clone(),
        Quantity::from(100_u32),
        dataspace_id,
        20,
        Hash::new(b"wrong-revision-lease"),
    );
    let mut world = World::default();
    insert_relay_allocation(&mut world, &matching_a);
    insert_relay_allocation(&mut world, &matching_b);
    insert_relay_allocation(&mut world, &wrong_revision);

    let selected_lease = if lease_a.as_ref() < lease_b.as_ref() {
        lease_a
    } else {
        lease_b
    };
    for lease_id in [lease_a, lease_b] {
        let executed_key: StatePath =
            VerifiedFeeSponsorVaultAllocation::usage_state_key_for(&lease_id)
                .parse()
                .expect("executed usage key");
        let settled_key: StatePath =
            VerifiedFeeSponsorVaultAllocation::settled_usage_state_key_for(&lease_id)
                .parse()
                .expect("settled usage key");
        world.smart_contract_state_mut_for_testing().insert(
            executed_key,
            norito::to_bytes(&Quantity::from(3_u32)).expect("executed usage"),
        );
        world.smart_contract_state_mut_for_testing().insert(
            settled_key,
            norito::to_bytes(&Quantity::from(6_u32)).expect("settled usage"),
        );
    }
    let world = world.block();

    let (selected, remaining) = select_fee_sponsor_relay_lease(
        &world,
        &program_id,
        4,
        &asset_definition_id,
        Some(dataspace_id),
        10,
        &Quantity::from(4_u32),
    )
    .expect("exact lease has four units remaining");
    assert_eq!(selected.lease_id, selected_lease);
    assert_eq!(remaining, Quantity::from(4_u32));

    let error = select_fee_sponsor_relay_lease(
        &world,
        &program_id,
        4,
        &asset_definition_id,
        Some(dataspace_id),
        10,
        &Quantity::from(5_u32),
    )
    .expect_err("settled usage must cap the proof-bound allocation");
    assert_eq!(error.code(), FeeRejectionCode::RelayCapacityUnavailable);
}

#[test]
fn sponsor_relay_lease_selection_aggregates_same_asset_and_selects_distinct_assets() {
    let program_id = FeeSponsorProgramId::new(
        checked_account_id(),
        "multi-asset-relay".parse().expect("program name"),
    );
    let domain_id = DomainId::try_new("relay_multi", "universal").expect("relay domain");
    let shared_asset = AssetDefinitionId::new(
        domain_id.clone(),
        "shared".parse().expect("shared asset name"),
    );
    let distinct_asset =
        AssetDefinitionId::new(domain_id, "distinct".parse().expect("distinct asset name"));
    let dataspace_id = DataSpaceId::new(23);
    let shared_lease = Hash::new(b"shared-component-relay-lease");
    let distinct_lease = Hash::new(b"distinct-component-relay-lease");
    let mut world = World::default();
    insert_relay_allocation(
        &mut world,
        &relay_allocation_fixture(
            program_id.clone(),
            7,
            shared_asset.clone(),
            Quantity::from(10_u32),
            dataspace_id,
            20,
            shared_lease,
        ),
    );
    insert_relay_allocation(
        &mut world,
        &relay_allocation_fixture(
            program_id.clone(),
            7,
            distinct_asset.clone(),
            Quantity::from(8_u32),
            dataspace_id,
            20,
            distinct_lease,
        ),
    );
    let world = world.block();
    let same_asset_charges = [
        FeeChargeBound {
            kind: FeeChargeKind::Nexus,
            asset_definition_id: shared_asset.clone(),
            max_bound: Quantity::from(4_u32),
        },
        FeeChargeBound {
            kind: FeeChargeKind::PipelineGas,
            asset_definition_id: shared_asset.clone(),
            max_bound: Quantity::from(6_u32),
        },
    ];

    let same_asset_selection = select_fee_sponsor_relay_leases(
        &world,
        &program_id,
        7,
        Some(dataspace_id),
        10,
        &same_asset_charges,
    )
    .expect("aggregate lease capacity covers both same-asset components");

    assert_eq!(same_asset_selection.len(), 1);
    assert_eq!(same_asset_selection[&shared_asset].lease_id, shared_lease);
    assert_eq!(
        same_asset_selection[&shared_asset].remaining,
        Quantity::from(10_u32)
    );

    let distinct_asset_charges = [
        FeeChargeBound {
            kind: FeeChargeKind::Nexus,
            asset_definition_id: shared_asset.clone(),
            max_bound: Quantity::from(4_u32),
        },
        FeeChargeBound {
            kind: FeeChargeKind::PipelineGas,
            asset_definition_id: distinct_asset.clone(),
            max_bound: Quantity::from(7_u32),
        },
    ];
    let distinct_asset_selections = select_fee_sponsor_relay_leases(
        &world,
        &program_id,
        7,
        Some(dataspace_id),
        10,
        &distinct_asset_charges,
    )
    .expect("each distinct charged asset has its own lease capacity");
    assert_eq!(distinct_asset_selections.len(), 2);
    assert_eq!(
        distinct_asset_selections[&shared_asset].lease_id,
        shared_lease
    );
    assert_eq!(
        distinct_asset_selections[&distinct_asset].lease_id,
        distinct_lease
    );

    let over_capacity = [
        FeeChargeBound {
            kind: FeeChargeKind::Nexus,
            asset_definition_id: shared_asset.clone(),
            max_bound: Quantity::from(5_u32),
        },
        FeeChargeBound {
            kind: FeeChargeKind::PipelineGas,
            asset_definition_id: shared_asset,
            max_bound: Quantity::from(6_u32),
        },
    ];
    let error = select_fee_sponsor_relay_leases(
        &world,
        &program_id,
        7,
        Some(dataspace_id),
        10,
        &over_capacity,
    )
    .expect_err("same-asset components must be checked as one lease charge");
    assert_eq!(error.code(), FeeRejectionCode::RelayCapacityUnavailable);
}

#[test]
fn sponsor_relay_lease_selection_rejects_noncanonical_record_key() {
    let program_id = FeeSponsorProgramId::new(
        checked_account_id(),
        "relay-program".parse().expect("program name"),
    );
    let asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("relay", "universal").expect("relay domain"),
        "xor".parse().expect("asset name"),
    );
    let record = relay_allocation_fixture(
        program_id.clone(),
        1,
        asset_definition_id.clone(),
        Quantity::from(10_u32),
        DataSpaceId::UNIVERSAL,
        20,
        Hash::new(b"noncanonical-relay-lease"),
    );
    let mut world = World::default();
    let key: StatePath =
        format!("{VERIFIED_FEE_SPONSOR_VAULT_ALLOCATION_STATE_KEY_PREFIX}_noncanonical")
            .parse()
            .expect("noncanonical fixture key");
    let json = Json::try_new(record).expect("encode relay allocation JSON");
    world.smart_contract_state_mut_for_testing().insert(
        key,
        norito::to_bytes(&json).expect("encode relay allocation state"),
    );
    let world = world.block();

    let error = select_fee_sponsor_relay_lease(
        &world,
        &program_id,
        1,
        &asset_definition_id,
        Some(DataSpaceId::UNIVERSAL),
        10,
        &Quantity::from(1_u32),
    )
    .expect_err("noncanonical allocation state must fail closed");
    assert_eq!(error.code(), FeeRejectionCode::InvalidProgramConfiguration);
}

#[test]
fn sponsor_relay_lease_consumption_tracks_direct_and_receipt_settlement() {
    let program_id = FeeSponsorProgramId::new(
        checked_account_id(),
        "relay-consumption".parse().expect("program name"),
    );
    let asset_definition_id = AssetDefinitionId::new(
        DomainId::try_new("relay_consumption", "universal").expect("relay domain"),
        "xor".parse().expect("asset name"),
    );
    let lease_id = Hash::new(b"relay-consumption-lease");
    let mut world = World::default();
    insert_relay_allocation(
        &mut world,
        &relay_allocation_fixture(
            program_id.clone(),
            9,
            asset_definition_id.clone(),
            Quantity::from(10_u32),
            DataSpaceId::UNIVERSAL,
            20,
            lease_id,
        ),
    );
    let state = state_for_executor_testing(world);
    let mut block = state.block(BlockHeader::new(nonzero!(10_u64), None, None, None, 0, 0));
    let mut state_transaction = block.transaction();
    state_transaction.current_dataspace_id = Some(DataSpaceId::UNIVERSAL);

    super::Executor::consume_fee_sponsor_relay_lease(
        &mut state_transaction,
        &program_id,
        9,
        &asset_definition_id,
        &Quantity::from(3_u32),
        true,
    )
    .expect("direct-settled PipelineGas consumes both usage counters");

    let executed_key =
        fee_sponsor_vault_allocation_usage_state_key(&lease_id).expect("executed usage key");
    let settled_key =
        fee_sponsor_vault_allocation_settled_usage_state_key(&lease_id).expect("settled usage key");
    assert_sponsor_usage_at(
        &state_transaction,
        &executed_key,
        &settled_key,
        Quantity::from(3_u32),
        Quantity::from(3_u32),
    );

    super::Executor::consume_fee_sponsor_relay_lease(
        &mut state_transaction,
        &program_id,
        9,
        &asset_definition_id,
        &Quantity::from(2_u32),
        false,
    )
    .expect("receipt-settled Nexus charge advances executed usage only");
    assert_sponsor_usage_at(
        &state_transaction,
        &executed_key,
        &settled_key,
        Quantity::from(5_u32),
        Quantity::from(3_u32),
    );

    super::Executor::consume_fee_sponsor_relay_lease(
        &mut state_transaction,
        &program_id,
        9,
        &asset_definition_id,
        &Quantity::from(1_u32),
        true,
    )
    .expect("a later direct charge must not mark the pending receipt as settled");
    assert_sponsor_usage_at(
        &state_transaction,
        &executed_key,
        &settled_key,
        Quantity::from(6_u32),
        Quantity::from(4_u32),
    );

    let error = super::Executor::consume_fee_sponsor_relay_lease(
        &mut state_transaction,
        &program_id,
        9,
        &asset_definition_id,
        &Quantity::from(5_u32),
        true,
    )
    .expect_err("insufficient remaining capacity must reject before usage mutation");
    assert!(matches!(error, ValidationFail::NotPermitted(_)));
    assert_sponsor_usage_at(
        &state_transaction,
        &executed_key,
        &settled_key,
        Quantity::from(6_u32),
        Quantity::from(4_u32),
    );
}

#[test]
fn detached_register_peer_forces_sequential_path() {
    let peer_id = make_peer_id();
    let isi = iroha_data_model::isi::register::RegisterPeerWithPop::new(peer_id, Vec::new());
    let mut delta = crate::state::DetachedStateTransactionDelta::default();

    let err = execute_instruction_detached(&alice(), &InstructionBox::from(isi), &mut delta)
        .expect_err("peer registration must be unsupported in detached mode");
    assert!(matches!(err, ValidationFail::InternalError(msg) if msg.contains("registration")));
}

#[test]
fn detached_unregister_peer_forces_sequential_path() {
    let peer_id = make_peer_id();
    let isi = iroha_data_model::isi::Unregister::peer(peer_id);
    let mut delta = crate::state::DetachedStateTransactionDelta::default();

    let err = execute_instruction_detached(&alice(), &InstructionBox::from(isi), &mut delta)
        .expect_err("peer removal must be unsupported in detached mode");
    assert!(matches!(err, ValidationFail::InternalError(msg) if msg.contains("removal")));
}

#[test]
fn detached_execute_trigger_forces_sequential_path() {
    let trigger_id = "detached_trigger".parse().expect("valid trigger id");
    let instruction = InstructionBox::from(iroha_data_model::isi::ExecuteTrigger::new(trigger_id));
    let mut delta = crate::state::DetachedStateTransactionDelta::default();

    let error = execute_instruction_detached(&alice(), &instruction, &mut delta)
        .expect_err("trigger execution needs the live executor and trigger state");
    assert!(matches!(error, ValidationFail::InternalError(message) if
        message.contains("live authorization") && message.contains("sequential")));
}

#[test]
fn detached_supply_changes_force_sequential_path() {
    let definition_id = iroha_data_model::asset::AssetDefinitionId::new(
        iroha_data_model::domain::DomainId::try_new("wonderland", "universal")
            .expect("valid domain id"),
        "rose".parse().expect("valid asset name"),
    );
    let asset_id = iroha_data_model::asset::AssetId::new(definition_id, alice());
    let instructions = [
        InstructionBox::from(iroha_data_model::isi::Mint::asset_quantity(
            1_u32,
            asset_id.clone(),
        )),
        InstructionBox::from(iroha_data_model::isi::Burn::asset_quantity(1_u32, asset_id)),
    ];

    for instruction in instructions {
        let mut delta = crate::state::DetachedStateTransactionDelta::default();
        let error = execute_instruction_detached(&alice(), &instruction, &mut delta)
            .expect_err("supply changes need canonical sequential execution");
        assert!(matches!(error, ValidationFail::InternalError(message) if
            message.contains("live authorization") && message.contains("sequential")));
    }
}

#[test]
fn detached_transfers_keep_authorization_in_the_canonical_executor() {
    let authority = alice();
    let other = checked_account_id();
    let destination = checked_account_id();
    let domain_id = DomainId::try_new("wonderland", "universal").expect("valid domain identifier");
    let definition_id =
        AssetDefinitionId::new(domain_id.clone(), "rose".parse().expect("valid asset name"));

    let delegated_asset = InstructionBox::from(Transfer::asset_quantity(
        AssetId::new(definition_id.clone(), other.clone()),
        1_u32,
        destination.clone(),
    ));
    let domain = InstructionBox::from(Transfer::domain(
        authority.clone(),
        domain_id.clone(),
        destination.clone(),
    ));
    let asset_definition = InstructionBox::from(Transfer::asset_definition(
        authority.clone(),
        definition_id,
        destination.clone(),
    ));
    let nft = InstructionBox::from(Transfer::nft(
        authority.clone(),
        NftId::new(domain_id, "ticket".parse().expect("valid NFT name")),
        destination,
    ));

    for instruction in [delegated_asset, domain, asset_definition, nft] {
        let mut delta = crate::state::DetachedStateTransactionDelta::default();
        let error = execute_instruction_detached(&authority, &instruction, &mut delta)
            .expect_err("authorization-sensitive transfers must execute sequentially");
        assert!(matches!(error, ValidationFail::InternalError(message) if
            message.contains("sequential authorization")));
    }

    let owned_definition = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("valid domain identifier"),
        "owned".parse().expect("valid asset name"),
    );
    let owned_source = AssetId::new(owned_definition, authority.clone());
    let owned_transfer = InstructionBox::from(Transfer::asset_quantity(
        owned_source.clone(),
        1_u32,
        other.clone(),
    ));
    let mut delta = crate::state::DetachedStateTransactionDelta::default();
    execute_instruction_detached(&authority, &owned_transfer, &mut delta)
        .expect("source-owned transparent transfer may use canonical detached replay");
    assert_eq!(
        delta.single_transfer_delta(),
        Some((owned_source, other, Quantity::from(1_u32)))
    );
}

#[test]
fn detached_contract_deployment_permission_mutation_forces_sequential_path() {
    let authority = alice();
    let instruction: InstructionBox =
        Grant::account_permission(contract_deployment_permission(), authority.clone()).into();
    let mut delta = crate::state::DetachedStateTransactionDelta::default();

    let error = execute_instruction_detached(&authority, &instruction, &mut delta)
        .expect_err("deployment permission mutation must fall back to the consensus gate");
    assert!(matches!(error, ValidationFail::InternalError(message) if
        message.contains("CanRegisterSmartContractCode")
            && message.contains("sequential consensus gate")));
}

#[test]
fn detached_asset_instructions_cannot_be_constructed_with_negative_quantities() {
    let negative = Numeric::new(-1_i32, 0);
    assert!(Quantity::try_from_numeric(negative).is_err());
}

#[test]
fn detached_nft_metadata_forces_sequential_authorization() {
    let nft_id: NftId = "nft_detached$wonderland.universal".parse().expect("nft id");
    let key: Name = "meta".parse().expect("key");
    let set = SetKeyValue::nft(nft_id, key, "value");
    let mut delta = crate::state::DetachedStateTransactionDelta::default();
    let error = execute_instruction_detached(&alice(), &InstructionBox::from(set), &mut delta)
        .expect_err("metadata authorization requires the live sequential world");
    assert!(matches!(error, ValidationFail::InternalError(message) if
        message.contains("live authorization") && message.contains("sequential")));
}
use std::collections::{BTreeMap, BTreeSet};

#[allow(dead_code)]
fn encode_load(rd: u8, base: u8, imm12: u16, funct3: u8) -> u32 {
    let imm = u32::from(imm12 & 0x0fff);
    (imm << 20)
        | ((u32::from(base) & 0x1f) << 15)
        | ((u32::from(funct3) & 0x7) << 12)
        | ((u32::from(rd) & 0x1f) << 7)
        | 0x03
}

#[allow(dead_code)]
fn encode_store(base: u8, rs: u8, imm12: u16, funct3: u8) -> u32 {
    let imm = u32::from(imm12 & 0x0fff);
    let imm_hi = (imm >> 5) & 0x7f;
    let imm_lo = imm & 0x1f;
    (imm_hi << 25)
        | ((u32::from(rs) & 0x1f) << 20)
        | ((u32::from(base) & 0x1f) << 15)
        | ((u32::from(funct3) & 0x7) << 12)
        | (imm_lo << 7)
        | 0x23
}

#[cfg(feature = "zk-preverify")]
#[test]
fn preverify_and_dedup_across_transactions_in_block() {
    use iroha_data_model::{
        proof::{
            ProofAttachment, ProofAttachmentList, ProofBox, VerifyingKeyBox, VerifyingKeyId,
            VerifyingKeyRecord,
        },
        transaction::{Executable, TransactionBuilder},
        zk::{BackendTag, OpenVerifyEnvelope},
    };
    use iroha_schema::Ident;
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};

    let (_sink_id, _sink_kp) = gen_account_in("wonderland");
    let (_sponsor_id, _sponsor_kp) = gen_account_in("wonderland");
    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain: Domain = Domain::new(domain_id.clone()).build(&ALICE_ID);
    let alice_account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
    let mut world = World::with([domain], [alice_account], []);
    let backend: Ident = "halo2/ipa".parse().expect("backend ident");
    let vk = VerifyingKeyBox::new(backend.clone(), vec![4u8, 5, 6]);
    let vk_id = VerifyingKeyId::new(backend.clone(), "vk_preverify");
    let vk_commitment = crate::zk::hash_vk(&vk);
    let mut vk_record = VerifyingKeyRecord::new_with_owner(
        1,
        "preverify",
        None,
        "test",
        iroha_data_model::zk::BackendTag::Halo2IpaPasta,
        "pasta",
        [0; 32],
        vk_commitment,
    );
    vk_record.status = iroha_data_model::confidential::ConfidentialStatus::Active;
    vk_record.vk_len = u32::try_from(vk.bytes.len()).expect("fixture vk length fits");
    vk_record.max_proof_bytes = 1024;
    vk_record.key = Some(vk);
    world.verifying_keys.insert(vk_id.clone(), vk_record);
    let state = test_state_with_chain(world, ChainId::from("test-chain"));
    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);

    // Build attachments with canonical envelope metadata so preverify
    // exercises deduplication after production-shaped proof admission.
    let envelope = OpenVerifyEnvelope::new(
        BackendTag::Halo2IpaPasta,
        "halo2/ipa:preverify",
        vk_commitment,
        b"preverify-test-schema".to_vec(),
        vec![1u8, 2, 3],
    );
    let proof = ProofBox::new(
        backend.clone(),
        norito::to_bytes(&envelope).expect("encode preverify envelope"),
    );
    let mut attachment = ProofAttachment::new_ref(backend, proof, vk_id);
    attachment.vk_commitment = Some(vk_commitment);
    let attachments = one_preverify_attachment(attachment.clone());
    let attachments_dup = one_preverify_attachment(attachment);

    let chain: iroha_data_model::ChainId = "test-chain".parse().unwrap();
    let tx1 = preverify_test_transaction(chain.clone(), attachments);
    let tx2 = preverify_test_transaction(chain, attachments_dup);

    let executor = super::Executor::Initial;
    let mut ivm_cache = crate::smartcontracts::ivm::cache::IvmCache::new();

    // First transaction preverify accepted
    {
        let mut state_tx = block.transaction();
        executor
            .execute_transaction(&mut state_tx, &ALICE_ID.clone(), tx1, &mut ivm_cache)
            .expect("preverify accepted");
    }

    // Second identical proof should be flagged as duplicate by per-block dedup
    {
        let mut state_tx = block.transaction();
        let res =
            executor.execute_transaction(&mut state_tx, &ALICE_ID.clone(), tx2, &mut ivm_cache);
        assert!(res.is_err(), "duplicate proof should be rejected");
    }
}

#[cfg(feature = "zk-preverify")]
#[test]
fn preverify_attachments_enforce_verifying_key_height_window() {
    use iroha_data_model::{
        proof::{
            ProofAttachment, ProofAttachmentList, ProofBox, VerifyingKeyBox, VerifyingKeyId,
            VerifyingKeyRecord,
        },
        transaction::{Executable, TransactionBuilder},
        zk::{BackendTag, OpenVerifyEnvelope},
    };
    use iroha_schema::Ident;
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};

    fn execute_with_window(
        activation_height: Option<u64>,
        withdraw_height: Option<u64>,
        block_height: u64,
    ) -> Result<(), ValidationFail> {
        let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
        let domain: Domain = Domain::new(domain_id).build(&ALICE_ID);
        let alice_account = Account::new(ALICE_ID.clone()).build(&ALICE_ID);
        let mut world = World::with([domain], [alice_account], []);

        let backend: Ident = "halo2/ipa".parse().expect("backend ident");
        let vk = VerifyingKeyBox::new(backend.clone(), vec![4u8, 5, 6]);
        let vk_id = VerifyingKeyId::new(backend.clone(), "vk_height_window");
        let vk_commitment = crate::zk::hash_vk(&vk);
        let mut vk_record = VerifyingKeyRecord::new_with_owner(
            1,
            "height-window",
            None,
            "test",
            BackendTag::Halo2IpaPasta,
            "pasta",
            [0xAA; 32],
            vk_commitment,
        );
        vk_record.status = iroha_data_model::confidential::ConfidentialStatus::Active;
        vk_record.activation_height = activation_height;
        vk_record.withdraw_height = withdraw_height;
        vk_record.vk_len = u32::try_from(vk.bytes.len()).expect("fixture vk length fits");
        vk_record.max_proof_bytes = 1024;
        vk_record.key = Some(vk);
        world.verifying_keys.insert(vk_id.clone(), vk_record);

        let envelope = OpenVerifyEnvelope::new(
            BackendTag::Halo2IpaPasta,
            "halo2/ipa:height-window",
            vk_commitment,
            b"height-window-public-inputs".to_vec(),
            vec![1u8, 2, 3],
        );
        let proof = ProofBox::new(
            backend.clone(),
            norito::to_bytes(&envelope).expect("encode preverify envelope"),
        );
        let mut attachment = ProofAttachment::new_ref(backend, proof, vk_id);
        attachment.vk_commitment = Some(vk_commitment);
        let tx = preverify_test_transaction(
            "test-chain".parse().unwrap(),
            one_preverify_attachment(attachment),
        );

        let state = test_state_with_chain(world, ChainId::from("test-chain"));
        let block_header = BlockHeader::new(
            std::num::NonZeroU64::new(block_height).expect("nonzero block height"),
            None,
            None,
            None,
            0,
            0,
        );
        let mut block = state.block(block_header);
        let mut state_tx = block.transaction();
        let executor = super::Executor::Initial;
        let mut ivm_cache = crate::smartcontracts::ivm::cache::IvmCache::new();
        executor.execute_transaction(&mut state_tx, &ALICE_ID.clone(), tx, &mut ivm_cache)
    }

    for (label, activation_height, withdraw_height, block_height) in [
        ("future", Some(2), None, 1),
        ("withdrawn", Some(1), Some(1), 1),
        ("expired", Some(1), Some(2), 2),
    ] {
        let err = execute_with_window(activation_height, withdraw_height, block_height)
            .expect_err("out-of-window verifying key must reject");
        match err {
            ValidationFail::NotPermitted(msg) => assert!(
                msg.contains("verifying key inactive"),
                "case {label}: unexpected error: {msg}"
            ),
            other => panic!("case {label}: unexpected error: {other:?}"),
        }
    }

    execute_with_window(Some(1), Some(2), 1)
        .expect("in-window active verifying key must preverify");
}

#[cfg(feature = "zk-preverify")]
#[test]
fn preverify_attachments_reject_non_production_backend_labels_before_vk_lookup() {
    use iroha_data_model::{
        proof::{ProofAttachment, ProofAttachmentList, ProofBox, VerifyingKeyId},
        transaction::{Executable, TransactionBuilder},
    };
    use iroha_schema::Ident;
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};

    let state = alice_domain_test_state();
    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);
    let executor = super::Executor::Initial;
    let mut ivm_cache = crate::smartcontracts::ivm::cache::IvmCache::new();

    for (idx, (backend, expected_msg)) in [
        (
            "halo2/ipa:production-ready",
            "readiness-claim proof backends",
        ),
        ("halo2/ipa:kzg", "trusted-setup proof backends"),
        ("halo2/ipa:dev-fixture", "developer-only proof backends"),
        ("halo2/unknown-native-v1", "unsupported proof backends"),
    ]
    .into_iter()
    .enumerate()
    {
        let backend_ident: Ident = backend.parse().expect("backend ident");
        let proof = ProofBox::new(
            backend_ident.clone(),
            vec![0xA0 | u8::try_from(idx).unwrap()],
        );
        let attachment = ProofAttachment::new_ref(
            backend_ident.clone(),
            proof,
            VerifyingKeyId::new(backend_ident, format!("missing_vk_{idx}")),
        );
        let tx = preverify_test_transaction(
            "test-chain".parse().unwrap(),
            one_preverify_attachment(attachment),
        );

        let mut state_tx = block.transaction();
        let err = executor
            .execute_transaction(&mut state_tx, &ALICE_ID.clone(), tx, &mut ivm_cache)
            .expect_err("non-production proof backend label must fail before vk lookup");
        match err {
            ValidationFail::NotPermitted(msg) => {
                assert!(
                    msg.contains(expected_msg),
                    "unexpected msg for {backend}: {msg}"
                );
                assert!(
                    !msg.contains("referenced verifying key missing"),
                    "backend classification for {backend} must precede vk lookup: {msg}"
                );
            }
            other => panic!("unexpected error for {backend}: {other:?}"),
        }
    }
}

#[cfg(feature = "zk-preverify")]
#[test]
fn preverify_attachments_reject_malformed_attachment_shapes_before_vk_lookup() {
    use iroha_data_model::{
        proof::{ProofAttachment, ProofAttachmentList, ProofBox, VerifyingKeyId},
        transaction::{Executable, TransactionBuilder},
    };
    use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR};

    let state = alice_domain_test_state();
    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);
    let executor = super::Executor::Initial;
    let mut ivm_cache = crate::smartcontracts::ivm::cache::IvmCache::new();

    let mut zero_vk_commitment = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        ProofBox::new("halo2/ipa".into(), vec![1, 2, 3]),
        VerifyingKeyId::new("halo2/ipa", "vk_preverify"),
    );
    zero_vk_commitment.vk_commitment = Some([0u8; 32]);

    let mut zero_envelope_hash = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        ProofBox::new("halo2/ipa".into(), vec![1, 2, 3]),
        VerifyingKeyId::new("halo2/ipa", "vk_preverify"),
    );
    zero_envelope_hash.envelope_hash = Some([0u8; 32]);

    let mut forged_envelope_hash = ProofAttachment::new_ref(
        "halo2/ipa".into(),
        ProofBox::new("halo2/ipa".into(), vec![1, 2, 3]),
        VerifyingKeyId::new("halo2/ipa", "vk_preverify"),
    );
    let mut forged_hash: [u8; 32] =
        iroha_crypto::Hash::new(&forged_envelope_hash.proof.bytes).into();
    forged_hash[0] ^= 0x80;
    forged_envelope_hash.envelope_hash = Some(forged_hash);

    assert!(matches!(
        ProofAttachmentList::try_from(Vec::new()),
        Err(iroha_data_model::proof::ProofAttachmentListError::Empty)
    ));

    let cases = [
        (
            "proof-backend-mismatch",
            one_preverify_attachment(ProofAttachment::new_ref(
                "halo2/ipa".into(),
                ProofBox::new("stark/fri".into(), vec![1, 2, 3]),
                VerifyingKeyId::new("halo2/ipa", "vk_preverify"),
            )),
            "proof.backend",
        ),
        (
            "nonportable-vk-ref-name",
            one_preverify_attachment(ProofAttachment::new_ref(
                "halo2/ipa".into(),
                ProofBox::new("halo2/ipa".into(), vec![1, 2, 3]),
                VerifyingKeyId::new("halo2/ipa", "VkPreverify"),
            )),
            "vk_ref",
        ),
        (
            "empty-proof-bytes",
            one_preverify_attachment(ProofAttachment::new_ref(
                "halo2/ipa".into(),
                ProofBox::new("halo2/ipa".into(), Vec::new()),
                VerifyingKeyId::new("halo2/ipa", "vk_preverify"),
            )),
            "proof.bytes",
        ),
        (
            "zero-vk-commitment",
            one_preverify_attachment(zero_vk_commitment),
            "vk_commitment",
        ),
        (
            "zero-envelope-hash",
            one_preverify_attachment(zero_envelope_hash),
            "envelope_hash",
        ),
        (
            "forged-envelope-hash",
            one_preverify_attachment(forged_envelope_hash),
            "envelope_hash",
        ),
    ];

    for (label, attachments, expected_msg) in cases {
        let tx = preverify_test_transaction("test-chain".parse().unwrap(), attachments);

        let mut state_tx = block.transaction();
        let err = executor
            .execute_transaction(&mut state_tx, &ALICE_ID.clone(), tx, &mut ivm_cache)
            .expect_err("malformed proof attachment must fail before vk lookup");
        match err {
            ValidationFail::NotPermitted(msg) => {
                assert!(
                    msg.contains(expected_msg),
                    "case {label}: expected {expected_msg:?} in error message: {msg}"
                );
                assert!(
                    !msg.contains("referenced verifying key missing"),
                    "case {label}: malformed attachment shape must reject before vk lookup: {msg}"
                );
            }
            other => panic!("case {label}: unexpected error: {other:?}"),
        }
    }
}

#[test]
fn initial_executor_denies_asset_definition_without_permission() {
    let alice_id = ALICE_ID.clone();
    let genesis_id = SAMPLE_GENESIS_ACCOUNT_ID.clone();

    let domain_id: DomainId = DomainId::try_new("wonderland", "universal").expect("domain id");
    let domain: Domain = Domain::new(domain_id.clone()).build(&genesis_id);
    let alice_account = Account::new(alice_id.clone()).build(&alice_id);
    let genesis_account = Account::new(genesis_id.clone()).build(&genesis_id);

    let world = World::with([domain], [alice_account, genesis_account], []);
    let state = state_with_committed_bootstrap(world);
    let header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = state.block(header);

    {
        let mut stx = block.transaction();
        Transfer::domain(genesis_id.clone(), domain_id.clone(), alice_id.clone())
            .execute(&genesis_id, &mut stx)
            .expect("domain transfer to succeed");
        stx.apply();
    }

    let executor = super::Executor::Initial;
    let asset_definition_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "invalid".parse().unwrap(),
    );
    let instruction = InstructionBox::from(Register::asset_definition({
        let __asset_definition_id = asset_definition_id;
        AssetDefinition::numeric(__asset_definition_id.clone())
            .with_name(__asset_definition_id.name().to_string())
    }));

    let mut stx = block.transaction();
    let res = executor.execute_instruction(&mut stx, &genesis_id, instruction);
    assert!(
        matches!(res, Err(ValidationFail::NotPermitted(_))),
        "initial executor should deny registering asset definition without permission"
    );
}
