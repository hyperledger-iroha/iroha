//! Native service capture, scheduled funded conversion, certified replay, and signed withdrawals.

#[cfg(any(unix, windows))]
#[path = "runtime_reward_crash_tests.rs"]
mod crash_tests;
#[path = "runtime_policy_history_tests.rs"]
mod policy_history_tests;

#[path = "runtime_reward_history_tests.rs"]
mod history_tests;
#[path = "runtime_staking_fee_tests.rs"]
mod staking_fee_tests;

use super::*;
use crate::sumeragi::test_chain::CertifiedTestChain;
use iroha_data_model::{
    fee_evidence::{FeeEvidencePayloadV1, FeeEvidenceTrustAnchorV1, FeeEvidenceWindowProofV1},
    isi::staking::ClaimPublicLaneRewards,
    nexus::{DelegationContract, PublicLaneMonetaryScopeV1, PublicLaneRewardClaimPlanV1},
    oracle::{
        FeedConfigVersion, Observation, ObservationBody, ObservationOutcome, ObservationValue,
    },
    validation_fee_rewards::{
        ValidationFeeExposurePage, ValidationFeeReferenceObservation,
        ValidationFeeRewardAllocation, ValidationFeeRewardExposure, ValidationFeeRewardsState,
        ValidationFeeServiceSnapshot, validation_fee_exposure_page_key,
        validation_fee_reward_state_key,
    },
};
use iroha_model_base::topology::LaneId;
use std::collections::BTreeMap;

// Original block admission rejects future timestamps. These deterministic
// historical instants straddle the Honiara earning-month boundary.
const CONVERSION_TIME: u64 = 1_735_689_600_000;
const EARNING_TIME: u64 = CONVERSION_TIME - 2 * 86_400_000;
const STAKE_PER_VALIDATOR: u32 = 5_000;
const SELF_BOND: u32 = 1_000;
const NOMINATIONS: [(u8, u32); 2] = [(3, 1_500), (4, 2_500)];
const COMMISSION_BPS: u16 = 1_250;

struct ScheduledRewardFixture {
    chain: CertifiedTestChain,
    binding: ValidationFeeTreasuryPayoutBindingV1,
    pool: WrapperFixture,
    issued_supply: [Quantity; 2],
    validator: AccountId,
    period: u64,
    production_pool: bool,
    two_validators: bool,
    prefix_hash: Hash,
}

impl ScheduledRewardFixture {
    fn assert_supply_preserved(&self, world: &impl WorldReadOnly) {
        assert_eq!(self.pool.reconciled_supply(world), self.issued_supply);
        assert_reward_stake(world, self.two_validators);
    }
}

/// The signed stake escrow is separate from the payout pool and every claimant.
fn assert_reward_stake(world: &impl WorldReadOnly, two_validators: bool) {
    let policy = world.parameters().require_staking_policy().unwrap();
    assert_eq!(policy.stake_asset_id, xor_asset());
    assert_eq!(policy.stake_escrow_account_id, account(7));
    let escrow = AssetId::new(
        policy.stake_asset_id.clone(),
        policy.stake_escrow_account_id.clone(),
    );
    let npos = world.sumeragi_npos_parameters().unwrap().unwrap();
    let mut total = Quantity::zero();
    for seed in [2, 5].into_iter().take(if two_validators { 2 } else { 1 }) {
        let key = (LaneId::SINGLE, account(seed));
        let record = world.public_lane_validators().get(&key).unwrap();
        assert!(record.self_stake >= npos.min_self_bond);
        assert_eq!(record.total_stake, Quantity::from(STAKE_PER_VALIDATOR));
        assert_eq!(
            world.public_lane_stake_custody().get(&key),
            Some(&(escrow.clone(), record.total_stake.clone()))
        );
        total = total.checked_add(&record.total_stake).unwrap();
    }
    assert_eq!(
        world.public_lane_stake_reserves().get(&escrow),
        Some(&total)
    );
    assert_eq!(world.assets().get(&escrow).unwrap().as_ref(), &total);
}

fn reward_stake_config(
    deployer: &AccountId,
    start: u64,
    two_validators: bool,
    commission_bps: u16,
) -> crate::sumeragi::test_chain::TestChainConfig {
    use crate::sumeragi::test_chain::fixture_validators;
    use iroha_data_model::{
        block::consensus::PublicLaneStakingPolicy, isi::staking::RegisterPublicLaneValidator,
        nexus::PublicLaneMonetaryPlanV1, parameter::Parameter,
    };
    use iroha_model_base::metadata::Metadata;

    let mut config = validation_fee_payout_config(deployer, start);
    let xor = xor_asset();
    let escrow = AssetId::new(xor.clone(), account(7));
    let staking = iroha_genesis::default_staking_policy(xor.clone(), account(7), account(9));
    let original = config.genesis_parameters.iter_mut().find(|parameter| {
        matches!(parameter, Parameter::Custom(custom) if custom.id() == &PublicLaneStakingPolicy::parameter_id())
    }).expect("fixture authors the original monetary policy");
    *original = Parameter::Custom(staking.into_custom_parameter().unwrap());
    let terms = |operator: u8| {
        let mut metadata = Metadata::default();
        metadata.insert(
            DelegationContract::LIMIT.parse().unwrap(),
            u64::from(STAKE_PER_VALIDATOR - SELF_BOND) * 1_000_000_000,
        );
        let rate = if operator == 2 { commission_bps } else { 0 };
        metadata.insert(
            DelegationContract::COMMISSION.parse().unwrap(),
            u32::from(rate),
        );
        metadata
    };

    let seats = fixture_validators();
    for (index, seed) in [2, 5]
        .into_iter()
        .take(if two_validators { 2 } else { 1 })
        .enumerate()
    {
        let validator = account(seed);
        let source = AssetId::new(xor.clone(), validator.clone());
        let amount = Quantity::from(if seed == 2 {
            SELF_BOND
        } else {
            STAKE_PER_VALIDATOR
        });
        config
            .genesis_instructions
            .push(Mint::asset_quantity(amount.clone(), source.clone()).into());
        config.genesis_instructions.push(
            RegisterPublicLaneValidator::new(
                LaneId::SINGLE,
                validator.clone(),
                seats[index].0.clone(),
                validator,
                amount.clone(),
                terms(seed),
                PublicLaneMonetaryPlanV1::genesis_registration(source, escrow.clone(), amount),
            )
            .into(),
        );
    }
    config
}

fn prepared_nomination(
    chain: &CertifiedTestChain,
    seed: u8,
    amount: u32,
) -> iroha_data_model::isi::staking::BondPublicLaneStake {
    use crate::smartcontracts::isi::staking::preparation::prepare_public_lane_plan;
    use iroha_data_model::{
        isi::staking::BondPublicLaneStake,
        nexus::{
            PublicLanePreparationOperationV1, PublicLanePreparationRequestV1,
            PublicLanePrepareBondV1, PublicLanePreparedPlanV1,
        },
    };
    let validator = account(2);
    let staker = account(seed);
    let amount = Quantity::from(amount);
    let prepared = prepare_public_lane_plan(
        &chain.state().view(),
        PublicLanePreparationRequestV1 {
            lane_id: LaneId::SINGLE,
            valid_for_blocks: 1,
            operation: PublicLanePreparationOperationV1::Bond(PublicLanePrepareBondV1 {
                validator: validator.clone(),
                staker: staker.clone(),
                amount: amount.clone(),
            }),
        },
    )
    .unwrap();
    let PublicLanePreparedPlanV1::Monetary(monetary_plan) = prepared.plan else {
        panic!("expected a nomination plan");
    };
    assert_eq!(
        monetary_plan.source_asset,
        AssetId::new(xor_asset(), staker.clone())
    );
    assert_eq!(
        monetary_plan.destination_asset,
        AssetId::new(xor_asset(), account(7))
    );
    BondPublicLaneStake {
        lane_id: LaneId::SINGLE,
        validator,
        staker,
        amount,
        metadata: chain
            .state()
            .view()
            .world
            .public_lane_validators()
            .get(&(LaneId::SINGLE, account(2)))
            .unwrap()
            .metadata
            .clone(),
        monetary_plan,
    }
}

/// Execute the signed genesis registrations and both owner-signed nominations
/// before the payout lifecycle starts capturing service.
#[inline(never)]
fn funded_reward_chain(
    deployer: &AccountId,
    two_validators: bool,
    commission_bps: u16,
) -> CertifiedTestChain {
    let start = EARNING_TIME - 30_000;
    let mut config = reward_stake_config(deployer, start, two_validators, commission_bps);
    let xor = xor_asset();
    let seats = crate::sumeragi::test_chain::fixture_validators();
    for (seed, amount) in NOMINATIONS {
        config
            .genesis_instructions
            .push(Mint::asset_quantity(amount, AssetId::new(xor.clone(), account(seed))).into());
    }
    let (mut chain, _, _, _) =
        signed_original_fixtures::signed_fee_registry_root_fixture_with_config(config);
    assert_eq!(chain.validators(), seats.as_slice());
    for (seed, amount) in NOMINATIONS {
        let bond = prepared_nomination(&chain, seed, amount);
        let at = start + chain.height() * 1_000;
        let signed = chain.sign(&key_pair(seed), [bond.into()], at);
        assert_eq!(chain.commit_at(at, vec![signed]), vec![true]);
    }
    assert_reward_stake(&chain.state().view().world, two_validators);
    chain
}

#[test]
fn signed_reward_stake_uses_eligible_principal_and_original_nomination_lots() {
    let chain = funded_reward_chain(&account(55), true, COMMISSION_BPS);
    let view = chain.state().view();
    let world = view.world();
    assert_eq!(
        world.asset_total_amount(&xor_asset()).unwrap(),
        Quantity::from(10_000_u32)
    );
    for (operator, seed, first, amount) in [
        (2, 2, 1, SELF_BOND),
        (2, 3, 3, 1_500),
        (2, 4, 4, 2_500),
        (5, 5, 1, STAKE_PER_VALIDATOR),
    ] {
        let share = world
            .public_lane_stake_shares()
            .get(&(LaneId::SINGLE, account(operator), account(seed)))
            .unwrap();
        assert_eq!(
            share.lots,
            BTreeMap::from([(first, Quantity::from(amount))])
        );
        assert!(share.pending_unbonds.is_empty());
        if operator != seed {
            let terms = DelegationContract::read(&share.metadata).unwrap().unwrap();
            assert_eq!(terms.commission_bps, COMMISSION_BPS);
            assert_eq!(
                terms.limit_xor_minor,
                Some(u64::from(STAKE_PER_VALIDATOR - SELF_BOND) * 1_000_000_000)
            );
        }
        assert!(
            world
                .assets()
                .get(&AssetId::new(xor_asset(), account(seed)))
                .is_none_or(|balance| balance.as_ref().is_zero())
        );
    }
    crate::state::validate_public_lane_stake_reserves_for_restore(world).unwrap();
}

fn install_reference_observations(
    stx: &mut crate::state::StateTransaction<'_, '_>,
    binding: &ValidationFeeTreasuryPayoutBindingV1,
    production_pool: bool,
    now: u64,
) {
    for seed in 10..13 {
        let body = ObservationBody {
            feed_id: binding.reference_feed_id.clone(),
            feed_config_version: FeedConfigVersion(1),
            slot: 1,
            provider_id: account(seed),
            connector_id: "signed_xor_per_sbd".into(),
            connector_version: 1,
            request_hash: Hash::new(b"production reward conversion reference"),
            outcome: ObservationOutcome::Value(ObservationValue::new(
                if production_pool { 1 } else { 2 },
                0,
            )),
            timestamp_ms: Some(now),
        };
        let observation = ValidationFeeReferenceObservation {
            observation: Observation::try_sign(body, key_pair(seed).private_key()).unwrap(),
            admitted_height: stx.block_height() - 1,
            admitted_at_ms: now,
        };
        let key = validation_fee_reward_state_key(
            binding,
            &format!(
                "Oracle/{}",
                hex::encode(Hash::new(account(seed).to_string().as_bytes()).as_ref())
            ),
        )
        .unwrap();
        stx.world
            .smart_contract_state
            .insert(key, norito::to_bytes(&observation).unwrap());
    }
}

#[inline(never)]
fn prepare_scheduled_reward_fixture(
    production_pool: bool,
    two_validators: bool,
) -> ScheduledRewardFixture {
    let deployer = account(55);
    let commission_bps = if production_pool && two_validators {
        COMMISSION_BPS
    } else {
        0
    };
    let mut chain = funded_reward_chain(&deployer, two_validators, commission_bps);
    while chain.height() < 19 {
        chain.commit_at(EARNING_TIME - 30_000 + chain.height() * 1_000, Vec::new());
    }
    let state = std::sync::Arc::clone(chain.state());
    let header = BlockHeader::new(
        std::num::NonZeroU64::new(20).unwrap(),
        state.view().latest_block_hash(),
        None,
        EARNING_TIME,
        0,
    );
    let mut setup_block = state.block(header);
    let pool = install_wrapper_fixture(&mut setup_block, &deployer, production_pool);
    let mut binding = treasury_payout_binding(pool.wrapper.clone(), &pool.wrapper_code);
    binding.pool_contract_address = pool.pool.clone();
    binding.pool_vault_account_id = pool.pool.subject_id();
    binding.pool_code_hash = pool.pool_hash.into();
    binding.reward_pool_account_id = pool.reward_pool.clone();
    let period = crate::validation_fee_rewards::earning_month(EARNING_TIME).unwrap();
    let validator = account(2);
    let mut positions = vec![(
        validator.clone(),
        commission_bps,
        BTreeMap::from([
            (validator.clone(), Quantity::from(SELF_BOND)),
            (account(3), Quantity::from(1_500_u32)),
            (account(4), Quantity::from(2_500_u32)),
        ]),
    )];
    if two_validators {
        positions.push((
            account(5),
            0,
            BTreeMap::from([(account(5), Quantity::from(STAKE_PER_VALIDATOR))]),
        ));
    }
    {
        let mut setup = setup_block.transaction_for_callback_testing();
        // Governance and collected credit are explicit component prestate.
        // The signed staking prefix already holds the principal in escrow.
        let registry = iroha_data_model::validation_fee::ValidationFeePolicyRegistryV1 {
            history: None,
            registered_policies: Vec::new(),
            payout_policies:
                iroha_data_model::validation_fee::ValidationFeePayoutPolicyRegistryV1 {
                    entries: vec![payout_registry_entry(&binding, 1, 19)],
                },
        };
        install_policy_registry_fixture(&registry, &mut setup);
        let mut feed = iroha_data_model::oracle::kits::price_xor_usd().feed_config;
        feed.feed_id = binding.reference_feed_id.clone();
        feed.feed_config_version = FeedConfigVersion(1);
        feed.providers = binding.reference_provider_accounts.clone();
        feed.min_signers = 3;
        feed.committee_size = 5;
        setup.world.oracle_feeds.insert(feed.feed_id.clone(), feed);
        install_reference_observations(&mut setup, &binding, production_pool, EARNING_TIME);
        let key = |leaf: &str| validation_fee_reward_state_key(&binding, leaf).unwrap();
        setup.world.smart_contract_state.insert(
            key("State"),
            norito::to_bytes(&ValidationFeeRewardsState {
                pending_sbd_total: 1_000,
                ..Default::default()
            })
            .unwrap(),
        );
        setup.world.smart_contract_state.insert(
            key(&format!("Pending/{period:020}")),
            norito::to_bytes(&1_000_u64).unwrap(),
        );
        assert_reward_stake(&setup.world, two_validators);
        crate::state::validate_public_lane_stake_reserves(&setup.world)
            .expect("canonical funded component staking custody");
        // Activation already installs this original pre-commit time trigger;
        // the enacted lifecycle pins it and rejects extra scheduled callbacks.
        assert_eq!(
            setup
                .world
                .triggers
                .time_triggers()
                .iter()
                .filter(
                    |(id, _)| crate::validation_fee::is_enacted_validation_fee_payout_trigger(
                        &setup, id
                    )
                )
                .count(),
            1
        );
        setup.apply();
    }
    // Capture actual issuance after every validator's stake has been funded.
    let issued_supply = pool.reconciled_supply(&setup_block.world);
    setup_block.commit_world_overlay_for_testing().unwrap();
    // Enactment at 19 makes 20 the first eligible parent. Its commission
    // and positions must first appear in the certified successor at 21.
    let service_key =
        validation_fee_reward_state_key(&binding, &format!("Service/{period:020}")).unwrap();
    chain.commit_at(EARNING_TIME + 2, Vec::new());
    assert_eq!(chain.height(), 20);
    assert!(
        state
            .view()
            .world
            .smart_contract_state
            .get(&service_key)
            .is_none()
    );
    chain.commit_at(EARNING_TIME + 1_002, Vec::new());
    assert_eq!(chain.height(), 21);
    {
        let view = state.view();
        let captured: ValidationFeeServiceSnapshot =
            norito::decode_from_bytes(view.world.smart_contract_state.get(&service_key).unwrap())
                .unwrap();
        assert_eq!(
            captured.service_blocks,
            positions
                .iter()
                .map(|(validator, ..)| (validator.clone(), 1))
                .collect()
        );
        for (validator, rate, stakes) in &positions {
            let page_key =
                validation_fee_exposure_page_key(&binding, period, validator, 0).unwrap();
            let page: ValidationFeeExposurePage =
                norito::decode_from_bytes(view.world.smart_contract_state.get(&page_key).unwrap())
                    .unwrap();
            assert_eq!(
                page.exposure,
                vec![ValidationFeeRewardExposure {
                    commission_bps: *rate,
                    service_blocks: 1,
                    stakes: stakes.clone(),
                }]
            );
        }
    }
    // Reference admission is component prestate at the next month; its original
    // signed observations are retained identically on both replay instances.
    chain.setup_world_at(CONVERSION_TIME, |stx| {
        install_reference_observations(stx, &binding, production_pool, CONVERSION_TIME);
    });
    let prefix_hash = crate::snapshot::canonical_state_snapshot_hash(chain.state()).unwrap();
    ScheduledRewardFixture {
        chain,
        binding,
        pool,
        issued_supply,
        validator,
        period,
        production_pool,
        two_validators,
        prefix_hash,
    }
}

fn replay_scheduled_reward_fixture(source: &ScheduledRewardFixture) -> ScheduledRewardFixture {
    let mut restored =
        prepare_scheduled_reward_fixture(source.production_pool, source.two_validators);
    assert!(!std::sync::Arc::ptr_eq(
        restored.chain.state(),
        source.chain.state()
    ));
    assert!(!std::sync::Arc::ptr_eq(
        restored.chain.kura(),
        source.chain.kura()
    ));
    assert_eq!(
        restored.prefix_hash, source.prefix_hash,
        "independent original component prestate"
    );
    restored
        .chain
        .replay_from(&source.chain)
        .expect("startup replays the original certified conversion and claims");
    let original = crate::snapshot::canonical_state_snapshot_hash(source.chain.state()).unwrap();
    assert_eq!(
        crate::snapshot::canonical_state_snapshot_hash(restored.chain.state()).unwrap(),
        original
    );
    restored
        .chain
        .replay_from(&source.chain)
        .expect("replaying the same original suffix is idempotent");
    source.assert_supply_preserved(&restored.chain.state().view().world);
    assert_eq!(
        crate::snapshot::canonical_state_snapshot_hash(restored.chain.state()).unwrap(),
        original
    );
    restored
}

#[test]
fn scheduled_production_conversion_automatically_funds_nominator_signed_claims() {
    scheduled_conversion_automatically_funds_nominator_signed_claims(true, false);
}

#[test]
fn scheduled_production_conversion_replays_two_validators_and_both_nominator_claims() {
    scheduled_conversion_automatically_funds_nominator_signed_claims(true, true);
}

#[test]
fn scheduled_funded_pool_conversion_automatically_funds_nominator_signed_claims() {
    scheduled_conversion_automatically_funds_nominator_signed_claims(false, false);
}

#[test]
fn scheduled_conversion_final_custody_transfer_failure_rolls_back_and_retries() {
    use iroha_data_model::{
        ValidationFail,
        asset::transfer_control::{
            ASSET_TRANSFER_CONTROL_METADATA_KEY, AssetTransferControlRecord,
            AssetTransferControlStoreV1,
        },
        block::execution_output::ExecutionOutputV1,
        events::{EventBox, trigger_completed::TriggerCompletedOutcome},
        isi::error::{AssetTransferAdmissionError, InstructionExecutionError},
        transaction::error::TransactionRejectionReason,
        validation_fee_rewards::ValidationFeeConversionAttempt,
    };

    let mut fixture = prepare_scheduled_reward_fixture(false, false);
    let failed_at = CONVERSION_TIME + 2;
    let custody = fixture.binding.treasury_account_id.clone();
    let xor = fixture.binding.xor_asset_id.clone();
    assert_ne!(custody, fixture.binding.pool_vault_account_id);
    let mut original_controls = None;
    fixture.chain.setup_world_at(failed_at, |stx| {
        // Only the third leg debits wrapper XOR: the first debits SBD and
        // the second debits pool XOR. Keep both earlier transfer controls intact.
        let mut control = AssetTransferControlRecord::new(xor.clone());
        control.blacklisted = true;
        let mut controls = AssetTransferControlStoreV1::default();
        controls.upsert(control);
        original_controls = stx
            .world
            .accounts
            .get_mut(&custody)
            .unwrap()
            .metadata_mut()
            .insert(
                ASSET_TRANSFER_CONTROL_METADATA_KEY.parse().unwrap(),
                iroha_primitives::json::Json::new(controls),
            );
    });
    assert!(
        original_controls.is_none(),
        "the fixture has no controls to overwrite"
    );
    let observe_monetary = |fixture: &ScheduledRewardFixture| {
        let view = fixture.chain.state().view();
        fixture.assert_supply_preserved(&view.world);
        let key = |leaf: &str| validation_fee_reward_state_key(&fixture.binding, leaf).unwrap();
        let state: ValidationFeeRewardsState =
            norito::decode_from_bytes(view.world.smart_contract_state.get(&key("State")).unwrap())
                .unwrap();
        // Finalized service and attempt evidence progress independently of a
        // failed callback. Every funded monetary field must remain unchanged.
        let monetary_state = (
            state.pending_sbd_total,
            state.reserved_xor,
            state.next_allocation,
            state.next_claim,
            state.conversion_day,
            state.converted_today_sbd,
            state.last_conversion_ms,
        );
        let pending = view
            .world
            .smart_contract_state
            .get(&key(&format!("Pending/{:020}", fixture.period)))
            .cloned();
        let families = [
            "Allocation/",
            "AllocationCursor",
            "Entitlement/",
            "Claim/",
            "Claimable/",
            "HistoryBalance/",
        ]
        .map(key);
        let receipts = view
            .world
            .smart_contract_state
            .iter()
            .filter(|(key, _)| {
                families
                    .iter()
                    .any(|prefix| key.as_ref().starts_with(prefix.as_ref()))
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<BTreeMap<_, _>>();
        let assets = view
            .world
            .assets
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<BTreeMap<_, _>>();
        (monetary_state, pending, receipts, assets)
    };
    let before = observe_monetary(&fixture);
    assert_eq!(
        (before.0.0, before.0.1, before.0.2, before.0.3),
        (1_000, 0, 0, 0)
    );
    assert!(before.2.is_empty());
    fixture.chain.take_events().unwrap();
    fixture.chain.commit_at(failed_at, Vec::new());
    let callbacks = fixture
        .chain
        .take_events()
        .unwrap()
        .into_iter()
        .filter_map(|event| {
            if let EventBox::TriggerCompleted(event) = event {
                Some(event)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(callbacks.len(), 1, "one scheduled conversion actually ran");
    let TriggerCompletedOutcome::Failure(_) = callbacks[0].outcome() else {
        panic!("final funded-custody transfer must reject: {callbacks:?}");
    };
    {
        // The completion's Display diagnostic is intentionally brief. The
        // original certified output retains the exact typed execution refusal.
        let committed = fixture.chain.committed(fixture.chain.height());
        let scheduled = committed
            .block()
            .execution_outputs()
            .iter()
            .filter_map(|output| match output {
                ExecutionOutputV1::Time(row)
                    if &row.invocation.trigger.trigger_id == callbacks[0].trigger_id() =>
                {
                    Some(row)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(scheduled.len(), 1, "one original scheduled output");
        let row = scheduled[0];
        assert_eq!(row.completions.len(), 1);
        assert_eq!(row.completions[0].outcome, *callbacks[0].outcome());
        let TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
            InstructionExecutionError::AssetTransferAdmission(
                AssetTransferAdmissionError::Blacklisted(message),
            ),
        )) = row.result.as_ref().unwrap_err()
        else {
            panic!("expected final XOR custody-transfer refusal: {row:#?}");
        };
        assert_eq!(
            message.to_string(),
            format!("account {custody} on asset definition {xor}"),
            "only the final transfer debits this wrapper's XOR"
        );
    }
    assert_eq!(
        observe_monetary(&fixture),
        before,
        "failed final transfer rolls back both earlier legs, pending credit and every funded receipt"
    );
    let failed_attempt = {
        let view = fixture.chain.state().view();
        let key = |leaf| validation_fee_reward_state_key(&fixture.binding, leaf).unwrap();
        let state: ValidationFeeRewardsState =
            norito::decode_from_bytes(view.world.smart_contract_state.get(&key("State")).unwrap())
                .unwrap();
        assert_eq!(state.last_attempt_height, fixture.chain.height());
        assert_eq!(state.last_attempt_ms, Some(failed_at));
        let attempt: ValidationFeeConversionAttempt = norito::decode_from_bytes(
            view.world
                .smart_contract_state
                .get(&key(&format!("Attempt/{}", fixture.chain.height())))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(attempt.attempted_at_ms, failed_at);
        assert_eq!(attempt.earning_period_start_ms, fixture.period);
        assert_eq!(attempt.sbd_minor, 1_000);
        assert_eq!(attempt.min_xor_minor, 19_800_000_000);
        attempt
    };
    let retry_at = failed_at + fixture.binding.min_interval_ms;
    fixture.chain.setup_world_at(failed_at + 1, |stx| {
        let metadata = stx.world.accounts.get_mut(&custody).unwrap().metadata_mut();
        if let Some(controls) = original_controls {
            metadata.insert(
                ASSET_TRANSFER_CONTROL_METADATA_KEY.parse().unwrap(),
                controls,
            );
        } else {
            metadata.remove(ASSET_TRANSFER_CONTROL_METADATA_KEY);
        }
    });
    fixture.chain.commit_at(retry_at - 1, Vec::new());
    assert_eq!(
        observe_monetary(&fixture),
        before,
        "removing the control cannot bypass the committed attempt interval"
    );
    fixture.chain.take_events().unwrap();
    fixture.chain.commit_at(retry_at, Vec::new());
    let callbacks = fixture
        .chain
        .take_events()
        .unwrap()
        .into_iter()
        .filter_map(|event| {
            if let EventBox::TriggerCompleted(event) = event {
                Some(event)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(callbacks.len(), 1);
    assert!(
        matches!(callbacks[0].outcome(), TriggerCompletedOutcome::Success),
        "{callbacks:?}"
    );
    {
        let view = fixture.chain.state().view();
        let key = |leaf| validation_fee_reward_state_key(&fixture.binding, leaf).unwrap();
        let receipt: ValidationFeeRewardAllocation = norito::decode_from_bytes(
            view.world
                .smart_contract_state
                .get(&key("Allocation/0"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(receipt.sequence, 0);
        assert_eq!(
            receipt.earning_period_start_ms,
            failed_attempt.earning_period_start_ms
        );
        assert_eq!(receipt.sbd_minor, failed_attempt.sbd_minor);
        assert_eq!(receipt.min_xor_minor, failed_attempt.min_xor_minor);
        assert_eq!(
            receipt.reference_observations,
            failed_attempt.reference_observations
        );
        assert_eq!(receipt.xor_minor, 20_000_000_000);
        assert_eq!(receipt.converted_at_ms, retry_at);
        assert!(
            view.world
                .smart_contract_state
                .get(&key("AllocationCursor"))
                .is_some()
        );
        assert!(
            view.world
                .smart_contract_state
                .get(&key(&format!("Pending/{:020}", fixture.period)))
                .is_none()
        );
        assert_eq!(
            view.world
                .assets
                .get(&AssetId::new(xor.clone(), fixture.pool.reward_pool.clone()))
                .unwrap()
                .as_ref(),
            &Quantity::from(20_u32)
        );
        assert!(view.world.assets.get(&fixture.pool.treasury_sbd).is_none());
        assert!(
            view.world
                .assets
                .get(&AssetId::new(xor.clone(), custody))
                .is_none()
        );
    }
    // The next original block automatically materializes the retry's funded page.
    fixture.chain.commit_at(retry_at + 1_000, Vec::new());
    for (index, (seed, expected)) in [(2, 4_u32), (3, 6_u32), (4, 10_u32)]
        .into_iter()
        .enumerate()
    {
        let claimant = account(seed);
        let fee_claim = crate::validation_fee_rewards::fee_reward_claim_plan(
            &fixture.chain.state().view().world,
            fixture.chain.height() + 1,
            &claimant,
            LaneId::SINGLE,
        )
        .unwrap()
        .expect("successful retry automatically accrues every eligible share");
        assert_eq!(fee_claim.amount, Quantity::from(expected));
        let claim = ClaimPublicLaneRewards {
            lane_id: LaneId::SINGLE,
            account: claimant.clone(),
            claim_plan: PublicLaneRewardClaimPlanV1 {
                network_scope: PublicLaneMonetaryScopeV1::Network(fixture.chain.network_id()),
                valid_until_height: fixture.chain.height() + 1,
                fee_claim,
            },
        };
        let now = retry_at + (u64::try_from(index).unwrap() + 2) * 1_000;
        let signed = fixture.chain.sign(&key_pair(seed), [claim.into()], now);
        assert_eq!(fixture.chain.commit_at(now, vec![signed]), vec![true]);
        let view = fixture.chain.state().view();
        assert_eq!(
            view.world
                .assets
                .get(&AssetId::new(xor.clone(), claimant))
                .unwrap()
                .as_ref(),
            &Quantity::from(expected)
        );
    }
    let view = fixture.chain.state().view();
    fixture.assert_supply_preserved(&view.world);
    let state_key = validation_fee_reward_state_key(&fixture.binding, "State").unwrap();
    let state: ValidationFeeRewardsState =
        norito::decode_from_bytes(view.world.smart_contract_state.get(&state_key).unwrap())
            .unwrap();
    assert_eq!(
        (
            state.pending_sbd_total,
            state.reserved_xor,
            state.next_allocation,
            state.next_claim
        ),
        (0, 0, 1, 3)
    );
    assert!(
        view.world
            .assets
            .get(&AssetId::new(xor.clone(), fixture.pool.reward_pool.clone()))
            .is_none()
    );
    crate::state::validate_public_lane_stake_reserves_for_restore(&view.world).expect(
        "failed conversion and exact retry preserve funded principal and reward conservation",
    );
}

#[test]
fn unserved_months_remain_reserved_across_replay_and_later_conversion() {
    // Split the same backed credit across two skipped months and the actual
    // service month. Rebuild this component prefix independently for replay.
    let prepare = || {
        let fixture = prepare_scheduled_reward_fixture(false, false);
        let second = crate::validation_fee_rewards::earning_month(fixture.period - 1).unwrap();
        let first = crate::validation_fee_rewards::earning_month(second - 1).unwrap();
        fixture.chain.setup_world_at(CONVERSION_TIME, |stx| {
            for (period, amount) in [(first, 40_u64), (second, 60), (fixture.period, 900)] {
                let key = validation_fee_reward_state_key(
                    &fixture.binding,
                    &format!("Pending/{period:020}"),
                )
                .unwrap();
                stx.world
                    .smart_contract_state
                    .insert(key, norito::to_bytes(&amount).unwrap());
            }
        });
        (fixture, first, second)
    };
    let (mut source, first, second) = prepare();
    let key = |leaf: &str| validation_fee_reward_state_key(&source.binding, leaf).unwrap();
    source.chain.commit_at(CONVERSION_TIME + 2, Vec::new());
    {
        let view = source.chain.state().view();
        let read = |leaf: &str| {
            view.world
                .smart_contract_state
                .get(&key(leaf))
                .map(|bytes| norito::decode_from_bytes::<u64>(bytes).unwrap())
        };
        assert_eq!(read(&format!("Unserved/{first:020}")), Some(40));
        assert_eq!(read(&format!("Pending/{first:020}")), None);
        assert_eq!(read(&format!("Pending/{second:020}")), Some(60));
        assert_eq!(read(&format!("Pending/{:020}", source.period)), Some(900));
        assert!(
            view.world
                .smart_contract_state
                .get(&key("Allocation/0"))
                .is_none()
        );
        crate::state::validate_public_lane_stake_reserves_for_restore(&view.world).unwrap();
    }
    let (mut restored, _, _) = prepare();
    restored.chain.replay_from(&source.chain).unwrap();
    assert_eq!(
        crate::snapshot::canonical_state_snapshot_hash(restored.chain.state()).unwrap(),
        crate::snapshot::canonical_state_snapshot_hash(source.chain.state()).unwrap()
    );
    restored
        .chain
        .commit_at(CONVERSION_TIME + 1_002, Vec::new());
    let view = restored.chain.state().view();
    let rows = &view.world.smart_contract_state;
    for (period, amount) in [(first, 40_u64), (second, 60)] {
        assert!(rows.get(&key(&format!("Pending/{period:020}"))).is_none());
        assert_eq!(
            norito::decode_from_bytes::<u64>(
                rows.get(&key(&format!("Unserved/{period:020}"))).unwrap()
            )
            .unwrap(),
            amount
        );
    }
    let allocation: ValidationFeeRewardAllocation =
        norito::decode_from_bytes(rows.get(&key("Allocation/0")).unwrap()).unwrap();
    assert_eq!(allocation.earning_period_start_ms, source.period);
    assert_eq!(allocation.sbd_minor, 900);
    let state: ValidationFeeRewardsState =
        norito::decode_from_bytes(rows.get(&key("State")).unwrap()).unwrap();
    assert_eq!(state.pending_sbd_total, 100);
    assert_eq!(
        view.world
            .assets
            .get(&restored.pool.treasury_sbd)
            .unwrap()
            .as_ref(),
        &Quantity::one()
    );
    crate::state::validate_public_lane_stake_reserves_for_restore(&view.world).unwrap();
}

#[test]
fn signed_nominator_claims_are_independent_and_failed_batches_roll_back() {
    let mut fixture = prepare_scheduled_reward_fixture(false, false);
    fixture.chain.commit_at(CONVERSION_TIME + 2, Vec::new());
    fixture.chain.commit_at(CONVERSION_TIME + 1_002, Vec::new());
    let observe = |fixture: &ScheduledRewardFixture| {
        let view = fixture.chain.state().view();
        let key = validation_fee_reward_state_key(&fixture.binding, "State").unwrap();
        let state: ValidationFeeRewardsState =
            norito::decode_from_bytes(view.world.smart_contract_state.get(&key).unwrap()).unwrap();
        let balances = [fixture.pool.reward_pool.clone(), account(3), account(4)].map(|owner| {
            view.world
                .assets
                .get(&AssetId::new(fixture.pool.xor.clone(), owner))
                .map_or_else(Quantity::zero, |balance| balance.as_ref().clone())
        });
        let plans = [3, 4].map(|seed| {
            crate::validation_fee_rewards::fee_reward_claim_plan(
                &view.world,
                fixture.chain.height() + 1,
                &account(seed),
                LaneId::SINGLE,
            )
            .unwrap()
        });
        (state.reserved_xor, state.next_claim, balances, plans)
    };
    let before = observe(&fixture);
    assert_eq!(before.0, 20_000_000_000);
    assert_eq!(before.1, 0);
    let first_plan = before.3[0].clone().unwrap();
    let parallel_plan = before.3[1].clone().unwrap();
    assert_eq!(first_plan.amount, Quantity::from(6_u32));
    assert_eq!(parallel_plan.amount, Quantity::from(10_u32));
    assert_eq!(first_plan.expected_claim_sequence, 0);
    assert_eq!(
        first_plan.expected_claim_sequence,
        parallel_plan.expected_claim_sequence
    );
    let deadline = fixture.chain.height() + 32;
    let claim = |seed, fee_claim| ClaimPublicLaneRewards {
        lane_id: LaneId::SINGLE,
        account: account(seed),
        claim_plan: PublicLaneRewardClaimPlanV1 {
            network_scope: PublicLaneMonetaryScopeV1::Network(fixture.chain.network_id()),
            valid_until_height: deadline,
            fee_claim,
        },
    };
    let first = claim(3, first_plan.clone());
    let parallel = claim(4, parallel_plan);
    let mut changed = first.clone();
    changed.claim_plan.fee_claim.amount = Quantity::from(7_u32);
    let timestamp = CONVERSION_TIME + (fixture.chain.height() + 1) * 1_000;
    let signed = fixture
        .chain
        .sign(&key_pair(3), [changed.into()], timestamp);
    assert_eq!(
        fixture.chain.commit_at(timestamp, vec![signed]),
        vec![false]
    );
    assert_eq!(
        observe(&fixture),
        before,
        "a signed overclaim changes no funded right"
    );
    let output = format!(
        "{:?}",
        fixture
            .chain
            .committed(fixture.chain.height())
            .block()
            .network_output_at(0)
    );
    assert!(
        output.contains("exact current signed monetary plan"),
        "{output}"
    );

    // The first instruction consumes the credit in its private transaction. The
    // second reaches the actual claim path and fails because that credit is gone.
    // The committed rejection must restore the first transfer and its receipt.
    let timestamp = CONVERSION_TIME + (fixture.chain.height() + 1) * 1_000;
    let signed = fixture.chain.sign(
        &key_pair(3),
        [first.clone().into(), first.clone().into()],
        timestamp,
    );
    assert_eq!(
        fixture.chain.commit_at(timestamp, vec![signed]),
        vec![false]
    );
    let output = format!(
        "{:?}",
        fixture
            .chain
            .committed(fixture.chain.height())
            .block()
            .network_output_at(0)
    );
    assert!(
        output.contains("no eligible reserved credit"),
        "second claim must execute after the first: {output}"
    );
    assert_eq!(
        observe(&fixture),
        before,
        "later instruction failure rolls back custody, receipt sequence and both entitlements"
    );
    fixture = replay_scheduled_reward_fixture(&fixture);
    assert_eq!(
        observe(&fixture),
        before,
        "certified rejection replay cannot publish the discarded first payment"
    );

    let timestamp = CONVERSION_TIME + (fixture.chain.height() + 1) * 1_000;
    // Independent quotes were prepared from the same custody snapshot. Execution
    // assigns consecutive receipt numbers without changing either signed quote.
    let first_signed = fixture
        .chain
        .sign(&key_pair(3), [first.clone().into()], timestamp);
    let parallel_signed = fixture
        .chain
        .sign(&key_pair(4), [parallel.into()], timestamp);
    assert_eq!(
        fixture
            .chain
            .commit_at(timestamp, vec![first_signed, parallel_signed]),
        vec![true, true]
    );
    {
        let view = fixture.chain.state().view();
        let mut beneficiaries = std::collections::BTreeSet::new();
        for sequence in 0..2 {
            let key =
                validation_fee_reward_state_key(&fixture.binding, &format!("Claim/{sequence}"))
                    .unwrap();
            let claim: iroha_data_model::validation_fee_rewards::ValidationFeeRewardClaim =
                norito::decode_from_bytes(view.world.smart_contract_state.get(&key).unwrap())
                    .unwrap();
            assert_eq!(claim.sequence, sequence);
            beneficiaries.insert(claim.beneficiary_id);
        }
        assert_eq!(
            beneficiaries,
            std::collections::BTreeSet::from([account(3), account(4)])
        );
        crate::state::validate_public_lane_stake_reserves_for_restore(&view.world).unwrap();
    }
    let after = observe(&fixture);
    assert_eq!(
        after.0, 4_000_000_000,
        "only the validator's entitlement remains reserved"
    );
    assert_eq!(after.1, 2);
    assert_eq!(
        after.2,
        [
            Quantity::from(4_u32),
            Quantity::from(6_u32),
            Quantity::from(10_u32)
        ]
    );
    assert!(after.3.iter().all(Option::is_none));
    let timestamp = CONVERSION_TIME + (fixture.chain.height() + 1) * 1_000;
    let signed = fixture.chain.sign(&key_pair(3), [first.into()], timestamp);
    assert_eq!(
        fixture.chain.commit_at(timestamp, vec![signed]),
        vec![false]
    );
    assert_eq!(
        observe(&fixture),
        after,
        "a newly signed replay cannot pay twice"
    );
    fixture = replay_scheduled_reward_fixture(&fixture);
    assert_eq!(observe(&fixture), after);
    crate::state::validate_public_lane_stake_reserves_for_restore(
        &fixture.chain.state().view().world,
    )
    .expect("signed retries and full certified replay preserve principal plus unpaid rewards");
}

/// Execute real scheduled funding for two validators, replay unfinished accrual,
/// then withdraw both validators' and both nominators' exact signed entitlements.
pub fn scheduled_two_validator_reward_replay() {
    scheduled_conversion_automatically_funds_nominator_signed_claims(false, true);
}

#[inline(never)]
fn scheduled_conversion_automatically_funds_nominator_signed_claims(
    production_pool: bool,
    two_validators: bool,
) {
    let mut fixture = prepare_scheduled_reward_fixture(production_pool, two_validators);
    // Pin the certified opening custody before conversion. The component registry
    // and collected SBD are prestate, outside the accounting interval under test.
    let opening_checkpoint = (production_pool && two_validators).then(|| {
        crate::sumeragi::finality::build_checkpoint(
            &fixture.chain.state().view(),
            fixture.chain.height(),
        )
        .expect("authenticated pre-conversion checkpoint")
    });
    let mut validators = vec![fixture.validator.clone()];
    if two_validators {
        validators.push(account(5));
    }
    validators.sort();
    fixture.chain.take_events().unwrap();
    fixture.chain.commit_at(CONVERSION_TIME + 2, Vec::new());
    let callback_events: Vec<_> = fixture
        .chain
        .take_events()
        .unwrap()
        .into_iter()
        .filter(|event| {
            matches!(
                event,
                iroha_data_model::events::EventBox::TriggerCompleted(_)
            )
        })
        .collect();
    let expected_xor_minor = if production_pool {
        9_960_034_988
    } else {
        20_000_000_000
    };
    {
        let view = fixture.chain.state().view();
        fixture.assert_supply_preserved(&view.world);
        let key = validation_fee_reward_state_key(&fixture.binding, "Allocation/0").unwrap();
        if view.world.smart_contract_state.get(&key).is_none() {
            let state_key = validation_fee_reward_state_key(&fixture.binding, "State").unwrap();
            let reward_state: ValidationFeeRewardsState =
                norito::decode_from_bytes(view.world.smart_contract_state.get(&state_key).unwrap())
                    .unwrap();
            drop(view);
            let header = fixture
                .chain
                .committed(fixture.chain.height())
                .block()
                .header();
            let mut probe_block = fixture.chain.state().block(header);
            let probe = probe_block.transaction_for_callback_testing();
            let offer = crate::validation_fee_rewards::conversion_offer(&probe, &fixture.binding);
            panic!(
                "scheduled conversion missing allocation; original callbacks={callback_events:#?}; reward state={reward_state:#?}; read-only same-height offer={offer:#?}; original outputs={:#?}",
                fixture
                    .chain
                    .committed(fixture.chain.height())
                    .block()
                    .execution_outputs()
            );
        }
        assert_eq!(
            callback_events.len(),
            1,
            "the pinned scheduled conversion executes once"
        );
        assert!(matches!(
            &callback_events[0],
            iroha_data_model::events::EventBox::TriggerCompleted(event)
                if matches!(event.outcome(), iroha_data_model::events::trigger_completed::TriggerCompletedOutcome::Success)
        ));
        let receipt: ValidationFeeRewardAllocation = norito::decode_from_bytes(
            view.world
                .smart_contract_state
                .get(&key)
                .expect("scheduled real effect validation reserves its actual XOR output"),
        )
        .unwrap();
        assert_eq!(receipt.earning_period_start_ms, fixture.period);
        assert_eq!(
            receipt.service_blocks,
            validators
                .iter()
                .map(|validator| (validator.clone(), 2))
                .collect()
        );
        assert_eq!(receipt.xor_minor, expected_xor_minor);
        assert_eq!(receipt.sbd_minor, 1_000);
        assert_eq!(
            receipt.gross_shares,
            validators
                .iter()
                .map(|validator| (
                    validator.clone(),
                    expected_xor_minor / u128::try_from(validators.len()).unwrap()
                ))
                .collect()
        );
        assert_eq!(
            view.world
                .assets
                .get(&AssetId::new(
                    fixture.pool.xor.clone(),
                    fixture.pool.reward_pool.clone()
                ))
                .unwrap()
                .as_ref(),
            &fixture.pool.expected_output
        );
        assert!(view.world.assets.get(&fixture.pool.treasury_sbd).is_none());
    }
    let expected_claims = match (production_pool, two_validators) {
        (true, false) => vec![(2, "1.992006998"), (3, "2.988010496"), (4, "4.980017494")],
        (false, false) => vec![(2, "4"), (3, "6"), (4, "10")],
        // Validator 2 earns floor(4,980,017,494 / 8) = 622,502,186 minor units.
        // Its 20% self position wins the last unit after the 20/30/50 split.
        (true, true) => vec![
            (2, "1.494005248"),
            (3, "1.307254592"),
            (4, "2.178757654"),
            (5, "4.980017494"),
        ],
        (false, true) => vec![(2, "2"), (3, "3"), (4, "5"), (5, "10")],
    };
    if !two_validators {
        // The one-validator control replays funding before any page is credited.
        fixture = replay_scheduled_reward_fixture(&fixture);
    }
    fixture.chain.commit_at(CONVERSION_TIME + 1_002, Vec::new());
    if two_validators {
        {
            let view = fixture.chain.state().view();
            let cursor =
                validation_fee_reward_state_key(&fixture.binding, "AllocationCursor").unwrap();
            assert!(
                view.world.smart_contract_state.get(&cursor).is_some(),
                "exactly one of two validator pages remains unfinished"
            );
            let first_validator = &validators[0];
            let mut credited = 0_u128;
            for &(seed, expected) in &expected_claims {
                let claimant = account(seed);
                let pending = crate::validation_fee_rewards::pending_fee_reward(
                    &view.world,
                    fixture.chain.height(),
                    &claimant,
                    LaneId::SINGLE,
                )
                .unwrap();
                let owner = if seed == 5 {
                    account(5)
                } else {
                    fixture.validator.clone()
                };
                if owner == *first_validator {
                    let pending = pending
                        .expect("first page has automatically credited all its staking owners");
                    assert_eq!(pending.amount, expected.parse::<Quantity>().unwrap());
                    credited = credited
                        .checked_add(
                            crate::validation_fee_rewards::minor_units(&pending.amount, 9).unwrap(),
                        )
                        .unwrap();
                } else {
                    assert!(
                        pending.is_none(),
                        "later validator page has not yet materialized"
                    );
                }
            }
            assert_eq!(credited, expected_xor_minor / 2);
            crate::state::validate_public_lane_stake_reserves_for_restore(&view.world)
                .expect("unfinished native funding and first-page custody reconcile");
        }
        // Independent startup executes the original certified conversion and
        // first entitlement block; the final validator page is still pending.
        fixture = replay_scheduled_reward_fixture(&fixture);
        {
            let view = fixture.chain.state().view();
            let cursor =
                validation_fee_reward_state_key(&fixture.binding, "AllocationCursor").unwrap();
            assert!(view.world.smart_contract_state.get(&cursor).is_some());
        }
        fixture.chain.commit_at(CONVERSION_TIME + 2_002, Vec::new());
    }
    {
        let view = fixture.chain.state().view();
        let cursor = validation_fee_reward_state_key(&fixture.binding, "AllocationCursor").unwrap();
        assert!(
            view.world.smart_contract_state.get(&cursor).is_none(),
            "each funded page credits exactly once"
        );
        crate::state::validate_public_lane_stake_reserves_for_restore(&view.world)
            .expect("the final hot entitlement still authenticates its compacted funding");
    }
    for &(seed, expected) in &expected_claims {
        let claimant = account(seed);
        let next_height = fixture.chain.height() + 1;
        let fee_claim = crate::validation_fee_rewards::fee_reward_claim_plan(
            &fixture.chain.state().view().world,
            next_height,
            &claimant,
            LaneId::SINGLE,
        )
        .unwrap()
        .expect("automatic entitlement needs no validator payout instruction");
        assert_eq!(fee_claim.amount, expected.parse::<Quantity>().unwrap());
        let retry_after_restart = production_pool && two_validators && seed == 2;
        let claim = ClaimPublicLaneRewards {
            lane_id: LaneId::SINGLE,
            account: claimant.clone(),
            claim_plan: PublicLaneRewardClaimPlanV1 {
                network_scope: PublicLaneMonetaryScopeV1::Network(fixture.chain.network_id()),
                valid_until_height: next_height + u64::from(retry_after_restart),
                fee_claim,
            },
        };
        let timestamp = CONVERSION_TIME + next_height * 1_000;
        let signed = fixture
            .chain
            .sign(&key_pair(seed), [claim.clone().into()], timestamp);
        assert_eq!(fixture.chain.commit_at(timestamp, vec![signed]), vec![true]);
        {
            let view = fixture.chain.state().view();
            fixture.assert_supply_preserved(&view.world);
            let expected_balance = expected.parse::<Quantity>().unwrap();
            assert_eq!(
                view.world
                    .assets
                    .get(&AssetId::new(fixture.pool.xor.clone(), claimant.clone()))
                    .unwrap()
                    .as_ref(),
                &expected_balance
            );
            assert!(
                crate::validation_fee_rewards::pending_fee_reward(
                    &view.world,
                    fixture.chain.height(),
                    &claimant,
                    LaneId::SINGLE
                )
                .unwrap()
                .is_none()
            );
        }
        if seed == 2 {
            // An independently reconstructed node replays the paid first claim;
            // the two nominators then make new authenticated withdrawals there.
            fixture = replay_scheduled_reward_fixture(&fixture);
            if retry_after_restart {
                use iroha_data_model::isi::error::InstructionExecutionError;

                // A fresh carrier signs the identical, still-valid instruction.
                // Only the consumed entitlement should prevent another payment.
                let at = timestamp + 1_000;
                let retry = fixture.chain.sign(&key_pair(seed), [claim.into()], at);
                assert_eq!(fixture.chain.commit_at(at, vec![retry]), [false]);
                let rejected = fixture.chain.committed(fixture.chain.height());
                let (_, output) = rejected.block().network_output_at(0).unwrap();
                assert_eq!(
                    output.result.as_ref().unwrap_err(),
                    &TransactionRejectionReason::Validation(ValidationFail::InstructionFailed(
                        InstructionExecutionError::InvariantViolation(
                            "signed fee reward claim has no eligible reserved credit".into(),
                        ),
                    ))
                );
            }
        }
    }
    // One later certified block compacts the final signed claim only after its
    // original authenticated evidence is durable. No lifetime receipt bodies or
    // zero beneficiary balances may accumulate in hot reward state.
    let next_height = fixture.chain.height() + 1;
    fixture
        .chain
        .commit_at(CONVERSION_TIME + next_height * 1_000, Vec::new());
    let view = fixture.chain.state().view();
    let checkpoint =
        validation_fee_reward_state_key(&fixture.binding, "HistoryCheckpoint").unwrap();
    assert!(view.world.smart_contract_state.get(&checkpoint).is_some());
    for family in [
        "Allocation/",
        "Entitlement/",
        "Claim/",
        "ExposureSource/",
        "HistoryBalance/",
        "HistoryJournal/",
    ] {
        let prefix = validation_fee_reward_state_key(&fixture.binding, family).unwrap();
        assert!(
            !view
                .world
                .smart_contract_state
                .range(prefix.clone()..)
                .next()
                .is_some_and(|(key, _)| key.as_ref().starts_with(prefix.as_ref())),
            "fully archived funded rights must not retain {family} bodies"
        );
    }
    let key = validation_fee_reward_state_key(&fixture.binding, "State").unwrap();
    let final_state: ValidationFeeRewardsState =
        norito::decode_from_bytes(view.world.smart_contract_state.get(&key).unwrap()).unwrap();
    fixture.assert_supply_preserved(&view.world);
    assert_eq!(final_state.reserved_xor, 0);
    assert_eq!(final_state.next_allocation, 1);
    assert_eq!(
        final_state.next_claim,
        u64::try_from(expected_claims.len()).unwrap()
    );
    assert!(
        view.world
            .assets
            .get(&AssetId::new(
                fixture.pool.xor.clone(),
                fixture.pool.reward_pool.clone()
            ))
            .is_none()
    );
    for validator in &validators {
        let recipient = AssetId::new(fixture.pool.xor.clone(), validator.clone());
        let (_, expected) = expected_claims
            .iter()
            .find(|(seed, _)| account(*seed) == *validator)
            .unwrap();
        assert_eq!(
            view.world.assets.get(&recipient).unwrap().as_ref(),
            &expected.parse::<Quantity>().unwrap()
        );
    }
    crate::state::validate_public_lane_stake_reserves_for_restore(&view.world)
        .expect("every withdrawal leaves both validators' original funded principal reserved");
    drop(view);
    if two_validators {
        // Pin the original closing decision independently of the recovering
        // node that will serve the archived receipts.
        let anchor = opening_checkpoint.map(|opening_checkpoint| FeeEvidenceTrustAnchorV1 {
            network_id: fixture.chain.network_id(),
            opening_checkpoint,
            closing_height: fixture.chain.height(),
            closing_block_hash: fixture.chain.committed(fixture.chain.height()).block_hash(),
        });
        // Replay every original signed withdrawal, then replay the same suffix
        // again to prove no second payment or entitlement can be fabricated.
        let replayed_claims = replay_scheduled_reward_fixture(&fixture);
        if let Some(anchor) = anchor {
            assert_replayed_reward_window(
                &replayed_claims,
                &anchor,
                &validators,
                expected_xor_minor,
                &expected_claims,
            );
        }
    }
}

#[inline(never)]
fn assert_replayed_reward_window(
    replayed: &ScheduledRewardFixture,
    anchor: &FeeEvidenceTrustAnchorV1,
    validators: &[AccountId],
    expected_xor_minor: u128,
    expected_claims: &[(u8, &str)],
) {
    use crate::query::native_receipts::fee_evidence_window_proof;
    use crate::validation_fee_rewards::{claim_evidence::SignedClaims, minor_units};
    use iroha_data_model::sumeragi_finality::SumeragiFinalityVerifier;

    let proof = fee_evidence_window_proof(&replayed.chain.state().view(), anchor)
        .expect("replay retains the complete certified window after hot receipts retire");
    let bytes = norito::encode_canonical(&proof).unwrap();
    let window: FeeEvidenceWindowProofV1 = norito::decode_canonical(&bytes).unwrap();
    window.verify(anchor).expect("portable native fee window");

    let checkpoint = &anchor.opening_checkpoint;
    let mut verifier = SumeragiFinalityVerifier::from_trusted_checkpoint(
        checkpoint,
        &anchor.network_id,
        checkpoint.chain_id(),
    )
    .unwrap();
    let mut signed = SignedClaims::default();
    let mut custody = Vec::new();
    let mut funding = Vec::new();
    let mut pages = Vec::new();
    let mut claims = Vec::new();
    for (index, block) in window.blocks.iter().enumerate() {
        if index > 0 {
            let verified = verifier.verify(&block.finality).unwrap();
            signed
                .observe(&verified, &block.evidence.records, &anchor.network_id)
                .unwrap();
        }
        for record in &block.evidence.records {
            match &record.payload {
                FeeEvidencePayloadV1::RewardCustody(snapshot) => {
                    assert_eq!(snapshot.binding, replayed.binding);
                    custody.push((
                        snapshot.state.pending_sbd_total,
                        snapshot.state.reserved_xor,
                        snapshot.reward_pool_xor_minor,
                    ));
                }
                FeeEvidencePayloadV1::RewardAllocation(allocation) => {
                    funding.push((allocation.sbd_minor, allocation.xor_minor));
                }
                FeeEvidencePayloadV1::RewardEntitlement(page) => {
                    pages.push(page.validator.clone());
                }
                FeeEvidencePayloadV1::RewardClaim(claim) => {
                    assert!(signed.paid(claim.sequence));
                    assert_eq!(claim.beneficiary_id, claim.account_id);
                    claims.push((index, claim));
                }
                _ => (),
            }
        }
    }
    assert_eq!(custody.len(), window.blocks.len());
    assert_eq!(custody[0], (1_000, 0, 0));
    assert_eq!(custody[1], (0, expected_xor_minor, expected_xor_minor));
    assert_eq!(custody.last(), Some(&(0, 0, 0)));
    assert_eq!(funding, [(1_000, expected_xor_minor)]);
    assert_eq!(pages, validators);
    assert_eq!(claims.len(), expected_claims.len());
    let paid_at = claims[0].0;
    assert_eq!(custody[paid_at + 1], custody[paid_at], "retry moved funds");
    for ((_, claim), &(seed, amount)) in claims.into_iter().zip(expected_claims) {
        assert_eq!(signed.replayed(claim.sequence), seed == 2);
        assert_eq!(claim.account_id, account(seed));
        assert_eq!(
            claim.xor_minor,
            minor_units(&amount.parse().unwrap(), 9).unwrap()
        );
    }
}
