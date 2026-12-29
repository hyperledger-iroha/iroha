//! Integration-style test: non-VM (native ISI) transaction gas metering and fee transfer.
#![allow(clippy::all, clippy::pedantic, clippy::nursery, clippy::restriction)]
#![allow(clippy::similar_names)]
use std::{borrow::Cow, num::NonZeroU64, sync::Arc};

use iroha_config::parameters::actual::{GasLiquidity, GasVolatility};
use iroha_core::{
    executor::Executor,
    gas as isi_gas,
    governance::manifest::LaneManifestRegistry,
    kura::Kura,
    query,
    smartcontracts::Execute,
    state::{State, World, WorldReadOnly},
    tx::{AcceptedTransaction, TransactionRejectionReason},
};
use iroha_data_model::prelude::*;
use iroha_data_model::transaction::signed::TransactionSignatureError;
use iroha_primitives::numeric::Numeric;
use iroha_test_samples::gen_account_in;
use ivm::{ProgramMetadata, encoding, instruction, kotodama::wide as kwide, syscalls as ivm_sys};
use mv::storage::StorageReadOnly;
use nonzero_ext::nonzero;

fn new_state(
    world: World,
    kura: Arc<Kura>,
    query_handle: query::store::LiveQueryStoreHandle,
    chain_id: ChainId,
) -> State {
    let mut state = State::new_with_chain_for_testing(world, kura, query_handle, chain_id);
    state.nexus.get_mut().enabled = false;
    let nexus = state.nexus_snapshot();
    let lane_manifests =
        Arc::new(LaneManifestRegistry::empty().rebind(&nexus.lane_catalog, &nexus.governance));
    state.install_lane_manifests(&lane_manifests);
    state
}

fn new_account_in_domain(account_id: &AccountId, _domain: &str) -> Account {
    Account::new(account_id.clone()).build(account_id)
}

struct GasFixture {
    state: State,
    chain: ChainId,
    payer: AccountId,
    payer_keypair: iroha_crypto::KeyPair,
    tech: AccountId,
    asset_definition: AssetDefinitionId,
    payer_asset: AssetId,
    tech_asset: AssetId,
    initial_balance: u128,
    rate: u64,
}

struct SponsorGasFixture {
    state: State,
    chain: ChainId,
    payer: AccountId,
    payer_keypair: iroha_crypto::KeyPair,
    sponsor: AccountId,
    asset_definition: AssetDefinitionId,
    payer_asset: AssetId,
    sponsor_asset: AssetId,
    custody_asset: AssetId,
    tech_asset: AssetId,
    initial_balance: u128,
    rate: u64,
}

fn gas_fixture(
    asset_name: &str,
    initial_balance: u128,
    rate: u64,
    route: Option<DataSpaceId>,
    chain: &str,
    seed_tech_balance: bool,
) -> GasFixture {
    let (payer, payer_keypair) = gen_account_in("wonderland");
    let (tech, _) = gen_account_in("ivm");
    let payer_domain =
        Domain::new(DomainId::try_new("wonderland", "universal").expect("payer domain"))
            .build(&payer);
    let tech_domain =
        Domain::new(DomainId::try_new("ivm", "universal").expect("tech domain")).build(&tech);
    let asset_definition = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("asset domain"),
        asset_name.parse().expect("asset name"),
    );
    let definition = route.map_or_else(
        || AssetDefinition::numeric(asset_definition.clone()),
        |_| {
            AssetDefinition::numeric(asset_definition.clone()).with_balance_scope_policy(
                iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted,
            )
        },
    );
    let asset_id = |account: &AccountId| {
        route.map_or_else(
            || AssetId::of(asset_definition.clone(), account.clone()),
            |dataspace| {
                AssetId::with_scope(
                    asset_definition.clone(),
                    account.clone(),
                    iroha_data_model::asset::AssetBalanceScope::Dataspace(dataspace),
                )
            },
        )
    };
    let payer_asset = asset_id(&payer);
    let tech_asset = asset_id(&tech);
    let mut balances = vec![Asset::new(
        payer_asset.clone(),
        Quantity::from(initial_balance),
    )];
    if seed_tech_balance {
        balances.push(Asset::new(tech_asset.clone(), Quantity::zero()));
    }
    let world = World::with_assets(
        [payer_domain, tech_domain],
        [
            new_account_in_domain(&payer, "wonderland"),
            new_account_in_domain(&tech, "ivm"),
        ],
        [definition.build(&payer)],
        balances,
        [],
    );
    let chain: ChainId = chain.parse().expect("test chain id");
    let mut state = new_state(
        world,
        Kura::blank_kura_for_testing(),
        query::store::LiveQueryStore::start_test(),
        chain.clone(),
    );
    configure_gas_pipeline(&mut state, &tech, &asset_definition, rate);
    GasFixture {
        state,
        chain,
        payer,
        payer_keypair,
        tech,
        asset_definition,
        payer_asset,
        tech_asset,
        initial_balance,
        rate,
    }
}

fn sponsor_gas_fixture(chain: &str) -> SponsorGasFixture {
    let (payer, payer_keypair) = gen_account_in("wonderland");
    let (sponsor, _) = gen_account_in("wonderland");
    let (custody, _) = gen_account_in("wonderland");
    let (tech, _) = gen_account_in("ivm");
    let payer_domain =
        Domain::new(DomainId::try_new("wonderland", "universal").expect("payer domain"))
            .build(&payer);
    let tech_domain =
        Domain::new(DomainId::try_new("ivm", "universal").expect("tech domain")).build(&tech);
    let asset_definition = AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").expect("asset domain"),
        "xor".parse().expect("asset name"),
    );
    let asset_id = |account: &AccountId| AssetId::of(asset_definition.clone(), account.clone());
    let payer_asset = asset_id(&payer);
    let sponsor_asset = asset_id(&sponsor);
    let custody_asset = asset_id(&custody);
    let tech_asset = asset_id(&tech);
    let initial_balance = 100_000;
    let rate = 10;
    let world = World::with_assets(
        [payer_domain, tech_domain],
        [
            new_account_in_domain(&payer, "wonderland"),
            new_account_in_domain(&sponsor, "wonderland"),
            new_account_in_domain(&custody, "wonderland"),
            new_account_in_domain(&tech, "ivm"),
        ],
        [AssetDefinition::numeric(asset_definition.clone()).build(&payer)],
        [
            Asset::new(sponsor_asset.clone(), Quantity::from(initial_balance)),
            Asset::new(payer_asset.clone(), Quantity::zero()),
        ],
        [],
    );
    let chain: ChainId = chain.parse().expect("test chain id");
    let mut state = new_state(
        world,
        Kura::blank_kura_for_testing(),
        query::store::LiveQueryStore::start_test(),
        chain.clone(),
    );
    configure_gas_pipeline(&mut state, &tech, &asset_definition, rate);
    {
        let nexus = state.nexus.get_mut();
        nexus.enabled = true;
        nexus.fees.sponsor_vault_custody_account_id = custody.clone();
    }
    SponsorGasFixture {
        state,
        chain,
        payer,
        payer_keypair,
        sponsor,
        asset_definition,
        payer_asset,
        sponsor_asset,
        custody_asset,
        tech_asset,
        initial_balance,
        rate,
    }
}

fn configure_gas_pipeline(
    state: &mut State,
    tech: &AccountId,
    asset_definition: &AssetDefinitionId,
    rate: u64,
) {
    let mut pipeline = state.pipeline.clone();
    pipeline.gas.tech_account_id = tech.to_string();
    pipeline.gas.accepted_assets = vec![asset_definition.to_string()];
    pipeline.gas.units_per_gas = vec![iroha_config::parameters::actual::GasRate {
        asset: asset_definition.to_string(),
        units_per_gas: rate,
        twap_local_per_xor: Numeric::one(),
        liquidity: GasLiquidity::Tier2,
        volatility: GasVolatility::Stable,
    }];
    state.set_pipeline(pipeline);
}

fn metadata_instruction(account: &AccountId) -> InstructionBox {
    iroha_data_model::isi::SetKeyValue::account(
        account.clone(),
        "k".parse().expect("metadata key"),
        iroha_primitives::json::Json::new("v"),
    )
    .into()
}

fn metered_native_executable(account: &AccountId) -> (InstructionBox, Executable, u64) {
    let instruction = metadata_instruction(account);
    let executable = Executable::from(core::iter::once(instruction.clone()));
    let used = match &executable {
        Executable::Instructions(instructions) => isi_gas::meter_instructions(instructions),
        _ => unreachable!("native fixture must contain instructions"),
    };
    assert!(used > 0);
    (instruction, executable, used)
}

fn authority_fee_payment(
    asset_definition: &AssetDefinitionId,
    capacity: u128,
    gas_limit: Option<NonZeroU64>,
) -> FeePaymentIntent {
    FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::PipelineGas,
            asset_definition.clone(),
            Quantity::from(capacity),
        )],
        gas_limit,
    )
}

fn signed_fee_transaction(
    chain: &ChainId,
    payer: &AccountId,
    payer_keypair: &iroha_crypto::KeyPair,
    executable: Executable,
    fee_payment: FeePaymentIntent,
) -> SignedTransaction {
    TransactionBuilder::new(chain.clone(), payer.clone(), fee_payment)
        .with_executable(executable)
        .sign(payer_keypair.private_key())
}

fn numeric_asset_balance(
    state_transaction: &iroha_core::state::StateTransaction<'_, '_>,
    asset_id: &AssetId,
) -> u128 {
    state_transaction
        .world
        .assets()
        .get(asset_id)
        .expect("test asset exists")
        .0
        .as_numeric()
        .try_mantissa_u128()
        .expect("test asset balance fits u128")
}

fn numeric_asset_balance_or_zero(
    state_transaction: &iroha_core::state::StateTransaction<'_, '_>,
    asset_id: &AssetId,
) -> u128 {
    state_transaction
        .world
        .assets()
        .get(asset_id)
        .map(|asset| {
            asset
                .0
                .as_numeric()
                .try_mantissa_u128()
                .expect("test asset balance fits u128")
        })
        .unwrap_or(0)
}

fn default_fee_sponsor_program_id(sponsor: &AccountId) -> FeeSponsorProgramId {
    FeeSponsorProgramId::new(
        sponsor.clone(),
        "default".parse().expect("default fee sponsor program"),
    )
}

fn provision_fee_sponsor_program(
    state_transaction: &mut iroha_core::state::StateTransaction<'_, '_>,
    sponsor: &AccountId,
    beneficiary: &AccountId,
    program_id: &FeeSponsorProgramId,
    asset_definition_id: &AssetDefinitionId,
    instruction: &InstructionBox,
    allocation: u128,
    activate_at_height: u64,
) {
    let setup_call_hash = iroha_crypto::Hash::new(
        format!("iroha:test:fee-sponsor-program-setup:{program_id}").as_bytes(),
    );
    let previous_call_hash = state_transaction.tx_call_hash.replace(setup_call_hash);
    let selector = FeeSponsorRuleSelector::NativeInstruction(
        iroha_data_model::nexus::FeeSponsorNativeInstructionSelector {
            wire_id: iroha_data_model::isi::instruction_wire_id(instruction)
                .expect("native instruction must have a registered wire id")
                .to_owned(),
            asset_definition_id: None,
        },
    );
    let revision = FeeSponsorProgramRevision {
        program_id: program_id.clone(),
        revision: 1,
        eligibility: FeeSponsorEligibility::EnrolledOnly,
        rules: vec![FeeSponsorRule {
            id: "allow_set_account_metadata"
                .parse()
                .expect("valid sponsor rule id"),
            effect: FeeSponsorRuleEffect::Allow,
            selectors: vec![selector],
        }],
        asset_budgets: vec![FeeSponsorAssetBudget {
            asset_definition_id: asset_definition_id.clone(),
            per_transaction: Quantity::from(allocation),
            per_block: Quantity::from(allocation),
            per_program_epoch: Quantity::from(allocation),
            per_beneficiary_epoch: Quantity::from(allocation),
            reserve_floor: Quantity::zero(),
            epoch_length_blocks: nonzero!(1_u64),
        }],
    };

    iroha_data_model::isi::nexus::CreateFeeSponsorProgram {
        program: FeeSponsorProgram::new(program_id.clone()),
    }
    .execute(sponsor, state_transaction)
    .expect("create fee sponsor program");
    iroha_data_model::isi::nexus::StageFeeSponsorProgramRevision { revision }
        .execute(sponsor, state_transaction)
        .expect("stage fee sponsor program revision");
    iroha_data_model::isi::nexus::EnrollFeeSponsorBeneficiary {
        program_id: program_id.clone(),
        beneficiary: beneficiary.clone(),
    }
    .execute(sponsor, state_transaction)
    .expect("enroll fee sponsor beneficiary");
    iroha_data_model::isi::nexus::FundFeeSponsorProgram {
        program_id: program_id.clone(),
        asset_definition_id: asset_definition_id.clone(),
        amount: Quantity::from(allocation),
    }
    .execute(sponsor, state_transaction)
    .expect("fund fee sponsor program");
    iroha_data_model::isi::nexus::ActivateFeeSponsorProgramRevision {
        program_id: program_id.clone(),
        revision: 1,
        activate_at_height,
    }
    .execute(sponsor, state_transaction)
    .expect("activate fee sponsor program revision");
    state_transaction.tx_call_hash = previous_call_hash;
}

fn assert_legacy_gas_limit_rejected(value: iroha_primitives::json::Json) {
    let (payer, keypair) = gen_account_in("wonderland");
    let mut metadata = Metadata::default();
    metadata.insert("gas_limit".parse().expect("metadata key"), value);
    let error = TransactionBuilder::new(
        "test-chain".parse().expect("test chain id"),
        payer.clone(),
        FeePaymentIntent::authority(Vec::new(), None),
    )
    .with_executable(Executable::from(core::iter::once(metadata_instruction(
        &payer,
    ))))
    .with_metadata(metadata)
    .try_sign(keypair.private_key())
    .expect_err("legacy gas_limit metadata must fail before signing");
    assert_eq!(
        error,
        TransactionSignatureError::InvalidFeePaymentIntent(
            "legacy transaction metadata key `gas_limit` is not supported".to_owned(),
        )
    );
}

#[test]
fn non_vm_instructions_charge_fees() {
    let fixture = gas_fixture("xor", 100_000, 10, None, "test-chain", false);
    let (_, executable, minimum_used) = metered_native_executable(&fixture.payer);
    let transaction = signed_fee_transaction(
        &fixture.chain,
        &fixture.payer,
        &fixture.payer_keypair,
        executable,
        authority_fee_payment(
            &fixture.asset_definition,
            fixture.initial_balance,
            NonZeroU64::new(1_000_000),
        ),
    );
    let executor = Executor::default();
    let block_header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = fixture.state.block(block_header);
    let mut state_tx = block.transaction();
    let mut ivm_cache = iroha_core::smartcontracts::ivm::cache::IvmCache::new();
    executor
        .execute_transaction(&mut state_tx, &fixture.payer, transaction, &mut ivm_cache)
        .expect("execution");

    assert!(state_tx.last_tx_gas_used >= minimum_used);
    let fee = u128::from(state_tx.last_tx_gas_used) * u128::from(fixture.rate);
    assert_eq!(
        numeric_asset_balance(&state_tx, &fixture.payer_asset),
        fixture.initial_balance - fee
    );
    assert_eq!(numeric_asset_balance(&state_tx, &fixture.tech_asset), fee);
}

#[test]
fn non_vm_instructions_charge_restricted_gas_asset_on_current_route() {
    let route = DataSpaceId::new(10);
    let fixture = gas_fixture("routegas", 100_000, 10, Some(route), "test-chain", false);
    let (_, executable, _) = metered_native_executable(&fixture.payer);
    let transaction = signed_fee_transaction(
        &fixture.chain,
        &fixture.payer,
        &fixture.payer_keypair,
        executable,
        authority_fee_payment(
            &fixture.asset_definition,
            fixture.initial_balance,
            NonZeroU64::new(1_000_000),
        ),
    );
    let executor = Executor::default();
    let block_header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = fixture.state.block(block_header);
    let mut state_tx = block.transaction();
    state_tx.current_dataspace_id = Some(route);
    let mut ivm_cache = iroha_core::smartcontracts::ivm::cache::IvmCache::new();
    executor
        .execute_transaction(&mut state_tx, &fixture.payer, transaction, &mut ivm_cache)
        .expect("execution");

    assert_eq!(state_tx.current_dataspace_id, Some(route));
    let fee = u128::from(state_tx.last_tx_gas_used) * u128::from(fixture.rate);
    assert_eq!(
        numeric_asset_balance(&state_tx, &fixture.payer_asset),
        fixture.initial_balance - fee
    );
    assert_eq!(numeric_asset_balance(&state_tx, &fixture.tech_asset), fee);
}

#[test]
fn non_vm_instructions_can_charge_gas_to_fee_sponsor() {
    let SponsorGasFixture {
        state,
        chain,
        payer: alice_id,
        payer_keypair: alice_kp,
        sponsor: sponsor_id,
        asset_definition: asset_def_id,
        payer_asset,
        sponsor_asset,
        custody_asset,
        tech_asset,
        initial_balance: init,
        rate,
    } = sponsor_gas_fixture("test-chain");

    let (instruction, executable, used) = metered_native_executable(&alice_id);

    let program_id = default_fee_sponsor_program_id(&sponsor_id);
    let fee_payment = FeePaymentIntent::sponsor(
        program_id.clone(),
        1,
        vec![FeeChargeLimit::new(
            FeeChargeKind::PipelineGas,
            asset_def_id.clone(),
            Quantity::from(init),
        )],
        None,
    );

    let tx = signed_fee_transaction(&chain, &alice_id, &alice_kp, executable, fee_payment);

    // 4) Execute after genesis and verify sponsored fee transfer.
    let executor = Executor::default();
    let block_header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);
    let mut state_tx = block.transaction();

    provision_fee_sponsor_program(
        &mut state_tx,
        &sponsor_id,
        &alice_id,
        &program_id,
        &asset_def_id,
        &instruction,
        init,
        2,
    );
    state_tx.nexus.enabled = false;

    let mut ivm_cache = iroha_core::smartcontracts::ivm::cache::IvmCache::new();
    executor
        .execute_transaction(&mut state_tx, &alice_id, tx, &mut ivm_cache)
        .expect("execution");

    // Used gas is recorded for block-level accounting
    assert!(state_tx.last_tx_gas_used >= used);

    // Fee = used * rate (units_per_gas)
    let fee = u128::from(state_tx.last_tx_gas_used) * u128::from(rate);

    // Funding moved the allocation into protocol custody; charging moves only the fee to tech.
    let payer_balance_after = numeric_asset_balance(&state_tx, &payer_asset);
    let sponsor_balance_after = numeric_asset_balance_or_zero(&state_tx, &sponsor_asset);
    let custody_balance_after = numeric_asset_balance(&state_tx, &custody_asset);
    let payee_balance_after = numeric_asset_balance(&state_tx, &tech_asset);

    assert_eq!(payer_balance_after, 0);
    assert_eq!(sponsor_balance_after, 0);
    assert_eq!(custody_balance_after, init - fee);
    assert_eq!(payee_balance_after, fee);
}

#[test]
fn non_vm_instructions_can_charge_gas_to_fee_sponsor_via_overlay_pipeline() {
    use iroha_core::block::{BlockBuilder, ValidBlock};

    let SponsorGasFixture {
        mut state,
        chain,
        payer: alice_id,
        payer_keypair: alice_kp,
        sponsor: sponsor_id,
        asset_definition: asset_def_id,
        payer_asset,
        sponsor_asset,
        custody_asset,
        tech_asset,
        initial_balance: init,
        rate: _,
    } = sponsor_gas_fixture("00000000-0000-0000-0000-000000000000");
    let program_id = default_fee_sponsor_program_id(&sponsor_id);
    let instruction = metadata_instruction(&alice_id);

    let setup_block = BlockBuilder::new(Vec::new())
        .chain(0, None)
        .sign(alice_kp.private_key())
        .unpack(|_| {});
    let setup_block_signed: SignedBlock = setup_block.clone().into();
    let mut setup_state_block = state.block(setup_block.header());
    let setup_valid =
        ValidBlock::validate_unchecked(setup_block.into(), &mut setup_state_block).unpack(|_| {});
    let setup_committed = setup_valid.commit_unchecked().unpack(|_| {});
    let _ = setup_state_block.apply_without_execution(&setup_committed, Vec::new());
    {
        let mut setup_state_tx = setup_state_block.transaction();
        setup_state_tx.nexus.enabled = true;
        provision_fee_sponsor_program(
            &mut setup_state_tx,
            &sponsor_id,
            &alice_id,
            &program_id,
            &asset_def_id,
            &instruction,
            init,
            1,
        );
        setup_state_tx.apply();
    }
    setup_state_block
        .commit()
        .expect("commit setup permission block");
    {
        let check_header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
        let mut check_block = state.block(check_header);
        let check_tx = check_block.transaction();
        let program = check_tx
            .world
            .fee_sponsor_programs()
            .get(&program_id)
            .expect("setup block must create the exact fee sponsor program");
        assert_eq!(program.lifecycle, FeeSponsorProgramLifecycle::Active);
        assert_eq!(program.active_revision, Some(1));
        assert!(
            check_tx
                .world
                .fee_sponsor_enrollments()
                .get(&iroha_data_model::nexus::FeeSponsorEnrollmentKey {
                    program_id: program_id.clone(),
                    beneficiary: alice_id.clone(),
                })
                .is_some(),
            "setup block must enroll the authority in the exact sponsor program"
        );
    }

    state.nexus.get_mut().enabled = false;

    let fee_payment = FeePaymentIntent::sponsor(
        program_id,
        1,
        vec![FeeChargeLimit::new(
            FeeChargeKind::PipelineGas,
            asset_def_id.clone(),
            Quantity::from(init),
        )],
        None,
    );
    let tx = signed_fee_transaction(
        &chain,
        &alice_id,
        &alice_kp,
        Executable::from(core::iter::once(instruction)),
        fee_payment,
    );

    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));
    // Build a height>1 block so genesis fee bypass never applies in this test.
    let block = BlockBuilder::new(vec![accepted])
        .chain(0, Some(&setup_block_signed))
        .sign(alice_kp.private_key())
        .unpack(|_| {});
    let mut state_block = state.block(block.header());
    let mut validation_events = Vec::new();
    let valid = ValidBlock::validate_unchecked(block.into(), &mut state_block)
        .unpack(|event| validation_events.push(format!("{event:?}")));
    let committed = valid
        .commit_unchecked()
        .unpack(|event| validation_events.push(format!("{event:?}")));
    let _ = state_block.apply_without_execution(&committed, Vec::new());
    state_block.commit().expect("commit block");

    let inspect_header = BlockHeader::new(nonzero!(3_u64), None, None, None, 0, 0);
    let mut inspect_block = state.block(inspect_header);
    let inspect_tx = inspect_block.transaction();
    let payer_balance_after = numeric_asset_balance(&inspect_tx, &payer_asset);
    let sponsor_balance_after = numeric_asset_balance_or_zero(&inspect_tx, &sponsor_asset);
    let custody_balance_after = numeric_asset_balance(&inspect_tx, &custody_asset);
    let account_after = inspect_tx
        .world
        .accounts()
        .get(&alice_id)
        .expect("authority account exists");
    assert!(
        account_after
            .metadata()
            .get(&"k".parse::<Name>().expect("metadata key"))
            .is_some(),
        "overlay transaction must apply instruction effects; validation_events={validation_events:?}"
    );
    assert_eq!(payer_balance_after, 0);
    assert_eq!(sponsor_balance_after, 0);
    assert!(custody_balance_after < init);
    let payee_balance_after = numeric_asset_balance_or_zero(&inspect_tx, &tech_asset);
    assert!(
        payee_balance_after > 0,
        "gas fee recipient must receive sponsored fee units"
    );
}

#[test]
fn genesis_overlay_pipeline_transactions_remain_fee_free() {
    use iroha_core::block::{BlockBuilder, ValidBlock};

    let GasFixture {
        mut state,
        chain,
        payer: alice_id,
        payer_keypair: alice_kp,
        tech: gas_id,
        asset_definition: asset_def_id,
        payer_asset,
        tech_asset,
        initial_balance: init,
        rate: _,
    } = gas_fixture(
        "xor",
        100_000,
        10,
        None,
        "00000000-0000-0000-0000-000000000000",
        true,
    );
    {
        let nexus = state.nexus.get_mut();
        nexus.enabled = true;
        nexus.fees.base_fee = Quantity::from(1_u32);
        nexus.fees.per_byte_fee = Quantity::zero();
        nexus.fees.per_instruction_fee = Quantity::zero();
        nexus.fees.per_gas_unit_fee = Quantity::from(1_u32);
        nexus.fees.fee_asset_id = asset_def_id.canonical_address();
        nexus.fees.fee_sink_account_id = gas_id.to_string();
    }

    let tx = signed_fee_transaction(
        &chain,
        &alice_id,
        &alice_kp,
        Executable::from(core::iter::once(metadata_instruction(&alice_id))),
        FeePaymentIntent::authority(Vec::new(), None),
    );

    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(tx));
    let block = BlockBuilder::new(vec![accepted])
        .chain(0, None)
        .sign(alice_kp.private_key())
        .unpack(|_| {});
    let mut state_block = state.block(block.header());
    let valid = ValidBlock::validate_unchecked(block.into(), &mut state_block).unpack(|_| {});
    let committed = valid.commit_unchecked().unpack(|_| {});
    let _ = state_block.apply_without_execution(&committed, Vec::new());
    state_block.commit().expect("commit genesis block");

    let inspect_header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut inspect_block = state.block(inspect_header);
    let inspect_tx = inspect_block.transaction();
    let account_after = inspect_tx
        .world
        .accounts()
        .get(&alice_id)
        .expect("authority account exists");
    assert!(
        account_after
            .metadata()
            .get(&"k".parse::<Name>().expect("metadata key"))
            .is_some(),
        "overlay transaction must apply instruction effects"
    );
    let payer_balance_after = numeric_asset_balance(&inspect_tx, &payer_asset);
    let payee_balance_after = numeric_asset_balance(&inspect_tx, &tech_asset);
    assert_eq!(payer_balance_after, init);
    assert_eq!(payee_balance_after, 0);
}

#[test]
fn non_vm_gas_limit_too_low_rejects() {
    // Minimal world: one domain/account/asset; no fee mapping needed for this negative test.
    let (alice_id, alice_kp) = gen_account_in("wonderland");
    let dom: Domain =
        Domain::new(DomainId::try_new("wonderland", "universal").unwrap()).build(&alice_id);
    let alice = new_account_in_domain(&alice_id, "wonderland");
    let asset_def_id: AssetDefinitionId = iroha_data_model::asset::AssetDefinitionId::new(
        DomainId::try_new("wonderland", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    let ad: AssetDefinition = AssetDefinition::numeric(asset_def_id.clone()).build(&alice_id);
    let world = World::with([dom], [alice], [ad]);
    let kura = Kura::blank_kura_for_testing();
    let query_handle = query::store::LiveQueryStore::start_test();
    let chain: ChainId = "test-chain".parse().unwrap();
    let state = new_state(world, kura, query_handle, chain.clone());

    // Single SetKeyValue<Account> instruction
    let instruction: InstructionBox = iroha_data_model::isi::SetKeyValue::account(
        alice_id.clone(),
        "k".parse().unwrap(),
        iroha_primitives::json::Json::new("v"),
    )
    .into();
    let exec = Executable::from(core::iter::once(instruction));
    let used = isi_gas::meter_instructions(match &exec {
        Executable::Instructions(v) => v.as_ref(),
        _ => unreachable!(),
    });
    assert!(used > 0);

    let gas_limit = NonZeroU64::new(used.saturating_sub(1))
        .expect("metered instruction usage must exceed one gas unit");
    let fee_payment = FeePaymentIntent::authority(
        vec![FeeChargeLimit::new(
            FeeChargeKind::PipelineGas,
            asset_def_id.clone(),
            Quantity::from(1_000_000_u64),
        )],
        Some(gas_limit),
    );

    let tx = iroha_data_model::transaction::TransactionBuilder::new(
        chain,
        alice_id.clone(),
        fee_payment,
    )
    .with_executable(exec)
    .sign(alice_kp.private_key());

    let executor = Executor::default();
    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = state.block(block_header);
    let mut state_tx = block.transaction();
    let mut ivm_cache = iroha_core::smartcontracts::ivm::cache::IvmCache::new();
    let res = executor.execute_transaction(&mut state_tx, &alice_id, tx, &mut ivm_cache);
    assert!(matches!(res, Err(ValidationFail::NotPermitted(_))));
}

#[test]
fn ivm_syscall_charges_fees() {
    let rate: u64 = 10;
    let gas_bound = 1_000_000_u64;
    let fee_capacity = u128::from(gas_bound) * u128::from(rate);
    let init = fee_capacity + 100;
    let fixture = gas_fixture("xor", init, rate, None, "test-chain", false);

    let scall = encoding::wide::encode_sys(
        instruction::wide::system::SCALL,
        u8::try_from(ivm_sys::SYSCALL_DEBUG_PRINT).expect("syscall id fits in u8"),
    );
    let mut program = ProgramMetadata {
        max_cycles: 1_000,
        ..ProgramMetadata::default()
    }
    .encode();
    program.extend_from_slice(&scall.to_le_bytes());
    program.extend_from_slice(&encoding::wide::encode_halt().to_le_bytes());

    let exec = Executable::Ivm(IvmBytecode::from_compiled(program));

    let tx = signed_fee_transaction(
        &fixture.chain,
        &fixture.payer,
        &fixture.payer_keypair,
        exec,
        authority_fee_payment(
            &fixture.asset_definition,
            fee_capacity,
            NonZeroU64::new(gas_bound),
        ),
    );

    let executor = Executor::default();
    let block_header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = fixture.state.block(block_header);
    let mut state_tx = block.transaction();
    let contract_route = iroha_data_model::nexus::DataSpaceId::new(10);
    state_tx.current_dataspace_id = Some(contract_route);
    let mut ivm_cache = iroha_core::smartcontracts::ivm::cache::IvmCache::new();
    executor
        .execute_transaction(&mut state_tx, &fixture.payer, tx, &mut ivm_cache)
        .expect("execution");
    assert_eq!(state_tx.current_dataspace_id, Some(contract_route));

    let scall_cost = ivm::gas::cost_of(scall).expect("SCALL must have gas cost");
    // DEBUG_PRINT charges deterministic host work gas on top of the SCALL opcode.
    let debug_print_host_gas = 16;
    let expected_debug_print_gas = scall_cost + debug_print_host_gas;
    assert_eq!(state_tx.last_tx_gas_used, expected_debug_print_gas);

    let fee = u128::from(state_tx.last_tx_gas_used) * u128::from(rate);
    let payer_balance_after = numeric_asset_balance(&state_tx, &fixture.payer_asset);
    let payee_balance_after = numeric_asset_balance(&state_tx, &fixture.tech_asset);
    assert_eq!(payer_balance_after, init - fee);
    assert_eq!(payee_balance_after, fee);
}

#[test]
fn legacy_gas_limit_metadata_string_is_rejected() {
    assert_legacy_gas_limit_rejected(iroha_primitives::json::Json::new("not-a-number"));
}

#[test]
fn legacy_gas_limit_metadata_zero_is_rejected() {
    assert_legacy_gas_limit_rejected(iroha_primitives::json::Json::new(0_u64));
}

#[test]
fn ivm_gas_fees_record_settlement_receipt() {
    let rate: u64 = 7;
    let gas_bound = 1_000_000_u64;
    let fee_capacity = u128::from(gas_bound) * u128::from(rate);
    let init = fee_capacity + 100;
    let fixture = gas_fixture("xor", init, rate, None, "test-chain", false);

    // 3) Build a minimal IVM program that consumes gas
    let mut code = Vec::new();
    code.extend_from_slice(&kwide::encode_add(1, 0, 0).to_le_bytes());
    code.extend_from_slice(&encoding::wide::encode_halt().to_le_bytes());
    let meta = ProgramMetadata {
        version_major: 1,
        version_minor: 0,
        mode: 0,
        vector_length: 0,
        max_cycles: 1_000_000,
        abi_version: 1,
    };
    let mut program = meta.encode();
    program.extend_from_slice(&code);

    let tx = signed_fee_transaction(
        &fixture.chain,
        &fixture.payer,
        &fixture.payer_keypair,
        Executable::Ivm(IvmBytecode::from_compiled(program)),
        authority_fee_payment(
            &fixture.asset_definition,
            fee_capacity,
            NonZeroU64::new(gas_bound),
        ),
    );
    let tx_hash = tx.hash();

    // 4) Execute after genesis and verify settlement receipt is recorded.
    let executor = Executor::default();
    let block_header = BlockHeader::new(nonzero!(2_u64), None, None, None, 0, 0);
    let mut block = fixture.state.block(block_header);
    let mut state_tx = block.transaction();
    let mut ivm_cache = iroha_core::smartcontracts::ivm::cache::IvmCache::new();
    executor
        .execute_transaction(&mut state_tx, &fixture.payer, tx, &mut ivm_cache)
        .expect("execution");

    assert!(state_tx.last_tx_gas_used > 0);
    let fee = u128::from(state_tx.last_tx_gas_used) * u128::from(rate);

    let mut receipts = state_tx.drain_settlement_records();
    let record = receipts
        .remove(&tx_hash)
        .expect("settlement receipt recorded");
    assert_eq!(record.asset_definition_id, fixture.asset_definition);
    assert_eq!(record.local_amount, Quantity::from(fee));
}

#[test]
fn rejected_tx_does_not_record_settlement_receipt_when_block_gas_limit_exceeded() {
    let fixture = gas_fixture("xor", 100_000, 10, None, "test-chain", false);
    let (_, executable, used) = metered_native_executable(&fixture.payer);
    let transaction = signed_fee_transaction(
        &fixture.chain,
        &fixture.payer,
        &fixture.payer_keypair,
        executable,
        authority_fee_payment(
            &fixture.asset_definition,
            fixture.initial_balance,
            NonZeroU64::new(1_000_000),
        ),
    );

    let block_header = BlockHeader::new(nonzero!(1_u64), None, None, None, 0, 0);
    let mut block = fixture.state.block(block_header);
    block.gas_limit_per_block = used.saturating_sub(1);

    let mut ivm_cache = iroha_core::smartcontracts::ivm::cache::IvmCache::new();
    let accepted = AcceptedTransaction::new_unchecked(Cow::Owned(transaction));
    let (_hash, res) = block.validate_transaction(accepted, &mut ivm_cache);
    assert!(matches!(
        res,
        Err(TransactionRejectionReason::Validation(
            ValidationFail::NotPermitted(_)
        ))
    ));

    let receipts = block.drain_settlement_records();
    assert!(receipts.is_empty(), "rejected tx must not emit receipts");
}
