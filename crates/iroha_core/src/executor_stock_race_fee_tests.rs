//! A race must stay affordable for an account that pays its own fees. A sponsor
//! must pay for the ordinary race steps of enrolled accounts and nothing else.
use std::num::{NonZeroU32, NonZeroU64};

use super::*;
use crate::{execution_attempt::ExecutionAttemptError, gas};
use iroha_data_model::{
    IntoKeyValue,
    account::AccountController,
    execution_proofs::{ExecutionProofEnvelopeV1, ExecutionPublicInputsV1},
    game::{
        GameAccessV1, GameCheckpointV1, GameCommitmentSetV1, GameInputCommitmentV1,
        GameInputRevealV1, GameManifestV1, GameOutcomeV1, GamePayoutPolicyV1, GameSlotSignatureV1,
        SignedStockCheckpointV1, stock_replay_profile_id_v1,
    },
    isi::game::{
        AdvanceGameDeadlineV1, ChallengeGameSessionV1, ClaimGamePayoutV1, CommitGameInputsV1,
        CommitStockCheckpointV1, ExpireGameSessionV1, JoinGameSessionV1, OpenGameSessionV1,
        RevealGameInputsV1, SettleStockSessionV1, StartGameSessionV1,
    },
    nexus::{
        FeeSponsorBudgetCounter, FeeSponsorEnrollment, FeeSponsorProgram, FeeSponsorVault,
        STOCK_RACE_FEE_CAP, STOCK_RACE_REPLAY_MAX_GAS, STOCK_RACE_STEP_MAX_GAS, StockRaceFeeError,
        StockRaceSponsorLimits, check_stock_race_tariff, max_race_fee, max_replay_fee,
        stock_race_sponsor_revision, stock_race_tariff, stock_race_wire_ids,
    },
};

const SEATS: u8 = 8;

fn session() -> Hash {
    Hash::new(b"stock race fee fixture")
}

fn signatures() -> Vec<GameSlotSignatureV1> {
    (0..SEATS)
        .map(|slot| GameSlotSignatureV1 {
            slot,
            signature: signature(),
        })
        .collect()
}

fn signature() -> Signature {
    Signature::from_bytes(&vec![1; Algorithm::MlDsa.signature_payload_len()])
}

/// The largest form of each ordinary step: eight seats, the full race length and
/// a certified pending frontier.
fn largest_steps(asset: &AssetDefinitionId, owner: &AccountId) -> [InstructionBox; 7] {
    let id = session();
    let manifest = GameManifestV1 {
        version: 1,
        application_id: id,
        profile_id: stock_replay_profile_id_v1(),
        application_parameters: vec![0; 4],
        min_participants: 2,
        max_participants: SEATS,
        batch_ticks: 6,
        max_ticks: 8_100,
        max_input_bytes: 12,
        max_participant_data_bytes: 1,
        access: GameAccessV1::Public,
        payout_policy: GamePayoutPolicyV1::EqualWinnersOrRefund,
    };
    let checkpoint = GameCheckpointV1 {
        session_id: id,
        epoch: 0,
        tick: 8_094,
        transcript_root: id,
        state_root: id,
        terminal: false,
    };
    let frontier = GameCommitmentSetV1 {
        session_id: id,
        epoch: 0,
        start_tick: checkpoint.tick,
        parent_transcript_root: id,
        commitments: vec![id; usize::from(SEATS)],
        signatures: signatures(),
    };
    let proof = ExecutionProofEnvelopeV1 {
        version: 1,
        profile_id: stock_replay_profile_id_v1(),
        proof_bytes: vec![0; 52],
        statement: ExecutionPublicInputsV1 {
            network_id: executor_test_network_id(b"stock-race-fees"),
            session_id: id,
            manifest_hash: id,
            roster_hash: id,
            dispute_root: id,
            transcript_root: id,
            outcome_hash: id,
        },
    };
    let outcome = GameOutcomeV1 {
        terminal_tick: 8_100,
        winner_slots: (0..SEATS).collect(),
        result: Vec::new(),
    };
    let input_key = KeyPair::try_from_seed(vec![7; 32], Algorithm::MlDsa)
        .unwrap()
        .public_key()
        .clone();
    [
        OpenGameSessionV1::new(id, manifest, asset.clone(), Quantity::from(1_u32), 100).into(),
        JoinGameSessionV1 {
            session_id: id,
            input_key,
            application_data: vec![0],
            resources: Vec::new(),
            invitation: Some(signature()),
            expected_manifest_hash: id,
            expected_asset_definition: asset.clone(),
            expected_stake: Quantity::from(1_u32),
        }
        .into(),
        StartGameSessionV1::new(id).into(),
        CommitStockCheckpointV1::new(
            id,
            SignedStockCheckpointV1 {
                checkpoint,
                signatures: signatures(),
                replay: vec![0; checkpoint.tick as usize * usize::from(SEATS)],
            },
            Some(frontier),
        )
        .into(),
        SettleStockSessionV1::new(id, proof, outcome).into(),
        ClaimGamePayoutV1::new(id, 0, owner.clone(), Quantity::from(1_u32)).into(),
        ExpireGameSessionV1::new(id).into(),
    ]
}

fn dispute_steps() -> [InstructionBox; 5] {
    let id = session();
    let commit = |start_tick| {
        CommitGameInputsV1::new(GameInputCommitmentV1 {
            session_id: id,
            epoch: 0,
            start_tick,
            slot: 0,
            commitment: id,
            signature: signature(),
        })
        .into()
    };
    [
        ChallengeGameSessionV1::new(id, 0, 0, signature()).into(),
        commit(0),
        commit(8_094),
        RevealGameInputsV1 {
            reveal: GameInputRevealV1 {
                session_id: id,
                epoch: 0,
                start_tick: 8_094,
                slot: 0,
                payload: vec![0; 12],
                salt: id,
            },
        }
        .into(),
        AdvanceGameDeadlineV1::new(id).into(),
    ]
}

/// One account has XOR and no enrollment. The driver is enrolled and has none.
struct Fixture {
    world: World,
    nexus: iroha_config::parameters::actual::Nexus,
    program_id: FeeSponsorProgramId,
    funded: AccountId,
    driver: AccountId,
}

impl Fixture {
    fn new(vault: &str) -> Self {
        let (mut world, mut nexus, _, payload) = multi_component_fee_quote_fixture();
        let funded = payload.authority;
        let (driver, _) = gen_account_in("fee_quote");
        let (id, value) = Account::new(driver.clone()).build(&funded).into_key_value();
        world.accounts.insert(id, value);
        // The Stock terms preserve the root's base and byte rates. Start from
        // the same zero-byte-price policy as the Taira tariff authoring tests.
        nexus.fees.base_fee = Quantity::zero();
        nexus.fees.per_byte_fee = Quantity::zero();
        nexus.fees.per_instruction_fee = "0.001".parse().unwrap();
        nexus.fees.per_gas_unit_fee = "0.00005".parse().unwrap();
        assert!(check_stock_race_tariff(&nexus.fees).is_err());
        nexus.fees = stock_race_tariff(nexus.fees).unwrap();
        author_component_fee_policy(&world, &nexus.fees);

        let program_id = FeeSponsorProgramId::new(
            nexus.fees.fee_sink_account_id.clone(),
            "sora_cars".parse().unwrap(),
        );
        let limits = StockRaceSponsorLimits {
            races_per_account_epoch: NonZeroU32::new(2).unwrap(),
            races_per_epoch: NonZeroU32::new(3).unwrap(),
            races_per_block: NonZeroU32::new(1).unwrap(),
            epoch_length_blocks: NonZeroU64::new(100).unwrap(),
            reserve_floor: Quantity::from(1_u32),
        };
        world.fee_sponsor_program_revisions.insert(
            FeeSponsorProgramRevisionKey::new(program_id.clone(), 1),
            stock_race_sponsor_revision(program_id.clone(), 1, &nexus.fees, &limits).unwrap(),
        );
        let mut program = FeeSponsorProgram::new(program_id.clone(), program_id.sponsor.clone());
        program.lifecycle = FeeSponsorProgramLifecycle::Active;
        program.active_revision = Some(1);
        world
            .fee_sponsor_programs
            .insert(program_id.clone(), program);
        let key = FeeSponsorEnrollmentKey {
            program_id: program_id.clone(),
            beneficiary: driver.clone(),
        };
        world.fee_sponsor_enrollments.insert(
            key.clone(),
            FeeSponsorEnrollment {
                key,
                enrolled_at_height: 1,
            },
        );
        let key = FeeSponsorVaultKey {
            program_id: program_id.clone(),
            asset_definition_id: nexus.fees.fee_asset_id.clone(),
        };
        world.fee_sponsor_vaults.insert(
            key.clone(),
            FeeSponsorVault {
                key,
                balance: vault.parse().unwrap(),
            },
        );
        Self {
            world,
            nexus,
            program_id,
            funded,
            driver,
        }
    }

    fn quote(
        &self,
        payer: &AccountId,
        sponsored: bool,
        instructions: impl IntoIterator<Item = InstructionBox>,
    ) -> Result<FeeAdmissionQuote, FeeRejectionCode> {
        let fees = if sponsored {
            FeePaymentIntent::sponsor(self.program_id.clone(), 1, Vec::new(), None)
        } else {
            FeePaymentIntent::authority(Vec::new(), None)
        };
        let payload = TransactionBuilder::new(
            executor_test_network_id(b"stock-race-fees"),
            payer.clone(),
            fees,
        )
        .with_instructions(instructions)
        .into_payload()
        .unwrap();
        match quote_nexus_fee_admission_draft(
            &self.world.view(),
            &self.nexus,
            &Pipeline::default(),
            &gas::DEFAULT_ZK_GAS,
            &payload,
            &iroha_test_samples::sample_account_witness(payer),
            0,
            None, /* World-only pre-genesis fee fixture */
            101,
            Some(DataSpaceId::UNIVERSAL),
        ) {
            Ok(draft) => Ok(draft.quote),
            Err(ExecutionAttemptError::Rejected(error)) => Err(error.code()),
            Err(ExecutionAttemptError::Deferred(reason)) => panic!("deferred quote: {reason:?}"),
        }
    }

    fn step(&self, index: usize) -> InstructionBox {
        largest_steps(&self.nexus.fees.fee_asset_id, &self.driver)[index].clone()
    }

    fn spend(&mut self, window: FeeSponsorBudgetWindow, amount: &Quantity) {
        let key = FeeSponsorBudgetCounterKey {
            program_id: self.program_id.clone(),
            asset_definition_id: self.nexus.fees.fee_asset_id.clone(),
            window,
        };
        self.world.fee_sponsor_budget_counters.insert(
            key.clone(),
            FeeSponsorBudgetCounter {
                key,
                spent: amount.clone(),
            },
        );
    }
}

#[test]
fn stock_tariff_refuses_the_default_genesis_byte_price() {
    let policy = iroha_config::parameters::defaults::nexus::fees::genesis_policy();
    assert!(check_stock_race_tariff(&policy).is_err());
    assert!(matches!(
        stock_race_tariff(policy),
        Err(StockRaceFeeError::AboveWalletLimit { .. })
    ));
}

#[test]
fn stock_race_bounds_cover_the_compiled_gas_schedule() {
    let fixture = Fixture::new("10");
    let steps = largest_steps(&fixture.nexus.fees.fee_asset_id, &fixture.driver);
    let ids = stock_race_wire_ids().unwrap();
    let key = KeyPair::try_from_seed(vec![9; 32], Algorithm::MlDsa).unwrap();
    let record =
        gas::account_controller_record_gas(&AccountController::single(key.public_key().clone()));
    let mut total = Quantity::zero();
    for (step, id) in steps.iter().zip(ids) {
        assert_eq!(iroha_data_model::isi::instruction_wire_id(step), Some(id));
        let used = gas::meter_instruction(step, &gas::DEFAULT_ZK_GAS).unwrap() + record;
        let replay = step.as_any().is::<CommitStockCheckpointV1>()
            || step.as_any().is::<SettleStockSessionV1>();
        let bound = if replay {
            STOCK_RACE_REPLAY_MAX_GAS
        } else {
            STOCK_RACE_STEP_MAX_GAS
        };
        assert!(used <= bound, "{id} uses {used} gas, above {bound}");
        let fee = compute_nexus_fee_amount(&fixture.nexus.fees, 0, 1, used).unwrap();
        assert!(
            fee <= STOCK_RACE_FEE_CAP.parse().unwrap(),
            "{id} costs {fee}"
        );
        assert!(fee <= max_replay_fee(&fixture.nexus.fees).unwrap());
        total = total.checked_add(&fee).unwrap();
        eprintln!("Stock race step {id}: gas={used} fee={fee}");
    }
    // All seven steps include a race that starts and one that expires.
    assert!(total <= max_race_fee(&fixture.nexus.fees).unwrap());
    // Commits and reveals pay for the record at their starting tick. The
    // challenge and deadline reserve a full race even at the first tick.
    let expected = [5_984, 584, 5_980, 5_855, 5_859];
    for (step, expected_gas) in dispute_steps().into_iter().zip(expected) {
        let id = iroha_data_model::isi::instruction_wire_id(&step).unwrap();
        assert!(!ids.contains(&id));
        let used = gas::meter_instruction(&step, &gas::DEFAULT_ZK_GAS).unwrap();
        assert_eq!(used, expected_gas, "{id}");
        assert!(
            used + record <= 32_000,
            "{id} exceeds the forced-step bound"
        );
    }
}

#[test]
fn stock_race_sponsor_pays_for_enrolled_drivers_and_race_steps_only() {
    let fixture = Fixture::new("10");
    let asset = fixture.nexus.fees.fee_asset_id.clone();
    for step in largest_steps(&asset, &fixture.driver) {
        // The driver has no XOR for fees. Only the sponsor can cover the step.
        let quote = fixture
            .quote(&fixture.driver, true, [step.clone()])
            .unwrap();
        assert_eq!(quote.program_revision, Some(1));
        assert_eq!(
            quote.debit_source,
            FeeDebitSource::SponsorProgram(fixture.program_id.clone())
        );
        assert!(quote.authority_balances.is_empty());
        assert_eq!(
            fixture.quote(&fixture.driver, false, [step.clone()]),
            Err(FeeRejectionCode::AuthorityPayerInsufficient)
        );
        // Any other account can still take every step at its own expense.
        assert_eq!(
            fixture.quote(&fixture.funded, true, [step.clone()]),
            Err(FeeRejectionCode::BeneficiaryNotEligible)
        );
        let quote = fixture.quote(&fixture.funded, false, [step]).unwrap();
        assert_eq!(
            quote.debit_source,
            FeeDebitSource::Account(fixture.funded.clone())
        );
        let [charge] = quote.charges.as_slice() else {
            panic!("one Nexus charge");
        };
        assert!(charge.max_bound <= STOCK_RACE_FEE_CAP.parse().unwrap());
    }

    let transfer: InstructionBox = Transfer::asset_quantity(
        AssetId::new(asset, fixture.driver.clone()),
        1_u32,
        fixture.funded.clone(),
    )
    .into();
    for refused in dispute_steps().into_iter().chain([
        transfer.clone(),
        Log::new(Level::INFO, "unrelated".to_owned()).into(),
    ]) {
        assert_eq!(
            fixture.quote(&fixture.driver, true, [refused.clone()]),
            Err(FeeRejectionCode::OperationNotAllowed)
        );
        // An allowed step cannot carry an unrelated instruction with it.
        assert_eq!(
            fixture.quote(&fixture.driver, true, [fixture.step(2), refused]),
            Err(FeeRejectionCode::OperationNotAllowed)
        );
    }
    // Eighty settlements cost at least 0.008 XOR in instruction fees alone,
    // above the 0.0076 XOR per-transaction budget even before metering gas.
    assert_eq!(
        fixture.quote(
            &fixture.driver,
            true,
            std::iter::repeat_n(fixture.step(4), 80)
        ),
        Err(FeeRejectionCode::ProgramTransactionLimitExceeded)
    );
}

#[test]
fn an_exhausted_or_paused_sponsor_never_blocks_a_paying_account() {
    let budget = |fixture: &Fixture| {
        fixture
            .world
            .fee_sponsor_program_revisions
            .view()
            .get(&FeeSponsorProgramRevisionKey::new(
                fixture.program_id.clone(),
                1,
            ))
            .unwrap()
            .asset_budgets[0]
            .clone()
    };
    let refuses = |fixture: &Fixture, code| {
        for step in [4, 5] {
            assert_eq!(
                fixture.quote(&fixture.driver, true, [fixture.step(step)]),
                Err(code)
            );
            // Settlement and claims stay open to an account that pays.
            let quote = fixture
                .quote(&fixture.funded, false, [fixture.step(step)])
                .unwrap();
            assert_eq!(quote.program_revision, None);
        }
    };

    let mut fixture = Fixture::new("10");
    let limits = budget(&fixture);
    fixture.spend(
        FeeSponsorBudgetWindow::BeneficiaryEpoch(FeeSponsorBeneficiaryEpochBudgetWindow {
            epoch: 1,
            beneficiary: fixture.driver.clone(),
        }),
        &limits.per_beneficiary_epoch,
    );
    refuses(&fixture, FeeRejectionCode::BeneficiaryEpochBudgetExhausted);

    let mut fixture = Fixture::new("10");
    fixture.spend(
        FeeSponsorBudgetWindow::ProgramEpoch(FeeSponsorProgramEpochBudgetWindow { epoch: 1 }),
        &limits.per_program_epoch,
    );
    refuses(&fixture, FeeRejectionCode::ProgramEpochBudgetExhausted);

    let mut fixture = Fixture::new("10");
    fixture.spend(
        FeeSponsorBudgetWindow::Block(FeeSponsorBlockBudgetWindow { height: 101 }),
        &limits.per_block,
    );
    refuses(&fixture, FeeRejectionCode::ProgramBlockBudgetExhausted);

    // The reserve floor of 1 XOR is never spendable.
    refuses(&Fixture::new("1.0001"), FeeRejectionCode::VaultInsufficient);

    let mut fixture = Fixture::new("10");
    let mut program = fixture
        .world
        .fee_sponsor_programs
        .view()
        .get(&fixture.program_id)
        .unwrap()
        .clone();
    program.lifecycle = FeeSponsorProgramLifecycle::Paused;
    fixture
        .world
        .fee_sponsor_programs
        .insert(fixture.program_id.clone(), program);
    refuses(&fixture, FeeRejectionCode::ProgramNotActive);
}
