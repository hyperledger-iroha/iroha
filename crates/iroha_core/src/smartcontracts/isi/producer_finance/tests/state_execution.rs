//! Article 18 through selected native dispatch, asset custody and the World journal.
//!
//! Only a pre-chain component World is used. The fixture supplies an empty predecessor
//! book, never a ballot, certificate or authorization. It cannot be admitted at startup.
//! Each step publishes an isolated World overlay, without claiming block finality.

use super::*;
use crate::{
    kura::Kura,
    query::store::LiveQueryStore,
    runtime::{activate_additions_for_testing, catalog::additions::PARLIAMENT_ANONYMOUS},
    smartcontracts::isi::domain::monetary_test_support,
    state::{State, StateBlock, World},
    sumeragi::{lanes::routing, test_chain::crypto_fixture_policy},
};
use iroha_crypto::Hash;
use iroha_data_model::{
    Registrable,
    account::Account,
    asset::{Asset, AssetDefinition},
    block::{BlockHeader, consensus::SumeragiRootScope},
    domain::Domain,
    isi::{Burn, InstructionBox, Transfer},
    nexus::AxtAssetIncarnationV1,
    parameter::{Parameter, system::SumeragiNposParameters},
    query::error::FindError,
    runtime::lifecycle::RuntimeRejectionV1,
};
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::NumericSpec;

mod office;
mod reserved;

fn opening() -> BTreeMap<AccountId, u64> {
    // The provider funds 200 of protection in both trials. Only the
    // subscribed loan draws its remaining 800. All amounts are minor units.
    [(1, 180), (6, 200), (7, 840), (11, 1_000)]
        .into_iter()
        .chain((13..=16).map(|i| (i, 50)))
        .map(|(i, amount)| (actor(i), amount))
        .collect()
}

// Use decimal parsing independent of the handler's integer-to-quantity conversion.
fn units(n: u64, scale: u32) -> Quantity {
    match scale {
        0 => Quantity::from(n),
        9 if n < 1_000_000_000 => format!("0.{n:09}").parse().unwrap(),
        _ => panic!("unexpected Article 18 denomination"),
    }
}

pub(super) fn fixture(mut terms: MandateV1, mintable: Mintable) -> (State, MandateV1) {
    let npos = SumeragiNposParameters::default();
    let (name, domain) = if terms.funding == FundingV1::Productive {
        // Take the actual network identity from its retained policy, never a
        // similarly named shell. The manager is not the asset owner.
        terms.currency = CurrencyV1 {
            asset: npos.xor_asset_definition_id.clone(),
            scale: 9,
        };
        ("XOR", None)
    } else {
        (
            "Shell",
            Some(DomainId::try_new("island", "universal").unwrap()),
        )
    };
    let asset = &terms.currency.asset;
    let issuer = actor(10);
    let definition = AssetDefinition::new(
        asset.clone(),
        name,
        NumericSpec::fractional(terms.currency.scale),
        AssetBalancePolicy::Global,
        domain.clone(),
    )
    .with_mintable(mintable)
    .build(&issuer);
    let mut world = World::with_assets(
        domain.map(|d| Domain::new(d).build(&issuer)),
        (1..=if terms.civic_policy.is_some() { 25 } else { 16 })
            .map(|i| Account::new(actor(i)).build(&actor(i))),
        [definition],
        opening().into_iter().map(|(owner, n)| {
            Asset::new(
                AssetId::new(asset.clone(), owner),
                units(n, terms.currency.scale),
            )
        }),
        [],
    );
    monetary_test_support::install(&mut world);
    if terms.funding == FundingV1::Productive {
        world
            .set_parameter_for_testing(Parameter::Custom(npos.into_custom_parameter()))
            .unwrap();
        crate::state::validate_network_xor_asset(&world.view(), asset).unwrap();
    }
    world
        .set_parameter_for_testing(crypto_fixture_policy().into_parameter().unwrap())
        .unwrap();
    world.axt_asset_incarnations.insert(
        asset.clone(),
        AxtAssetIncarnationV1::try_from_bytes(*Hash::new(name.as_bytes()).as_ref()).unwrap(),
    );
    {
        let mut block = world.block();
        block
            .set_parameter_for_testing(routing::test_support::metadata(SumeragiRootScope::Global))
            .unwrap();
        block.commit();
    }
    let state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    terms.root = *state.network_id_ref().as_bytes();
    let civic = terms.civic_policy.as_ref().map(|bytes| {
        let mut policy: CivicPolicyV1 = read_frame(bytes).unwrap();
        policy.escrow = terms.custody();
        policy
    });
    if let Some(policy) = &civic {
        terms.civic_policy = Some(frame(policy).unwrap());
    }
    {
        let mut block = at(&state, 9);
        let tx = block.transaction();
        assert!(!installed(tx.world.runtime_selection()));
        let op = facility_op(&terms, 200, 0, ActionV1::FundAdministration);
        let input = ExecuteEconomicOperationV1::new(&op).unwrap().into();
        assert_eq!(
            crate::runtime::resolve_executing(&tx, &input),
            Err(RuntimeRejectionV1::DefinitionInactive {
                wire_id: ExecuteEconomicOperationV1::WIRE_ID.to_owned(),
            }
            .into())
        );
        assert!(tx.world.economic_records.is_empty());
    }
    activate_additions_for_testing(&state.world, PARLIAMENT_ANONYMOUS.module).unwrap();
    activate_additions_for_testing(&state.world, PARLIAMENT_ECONOMICS.module).unwrap();
    let mut block = at(&state, 9);
    let mut tx = block.transaction();
    assert!(installed(tx.world.runtime_selection()));
    assert!(has_completion(&*tx.world));
    assert!(!iroha_data_model::governance::anonymous_ballot::parliament_ballot_qualified_v1());
    // Legal authority is deliberately absent. These four rows are solely the
    // initial data needed by the servicing handler in this isolated transaction.
    let id = terms.id().unwrap();
    for (name, value) in [
        (key("terms", id), encode(&terms).unwrap()),
        (
            key("origin", id),
            encode(&reads::MandateSummaryV1::new(&terms).unwrap()).unwrap(),
        ),
        (
            key("book", terms.facility),
            encode(&Book::new(&terms).unwrap()).unwrap(),
        ),
        (
            key("custody", digest(&terms.custody()).unwrap()),
            encode(&terms.facility).unwrap(),
        ),
    ] {
        tx.world.economic_records.insert(name, value);
    }
    if let Some(policy) = civic {
        let row = CivicStateV1::new(policy).unwrap();
        tx.world
            .economic_records
            .insert(key("civic", terms.facility), encode(&row).unwrap());
    }
    let (next, auth) = change(&terms, EconomicActionV1::Amend, 9);
    assert_eq!(enact(&mut tx.world, &auth, &next), Err(R::Unauthorized));
    assert_eq!(
        transaction_head(&tx.world, terms.facility),
        Ok(Some((1, id)))
    );
    assert!(authorization(&*tx.world, id).unwrap().is_none());
    assert_eq!(
        validate_restore(
            &*tx.world,
            tx.network_id(),
            tx.block_height(),
            Some(tx.block_unix_timestamp_ms())
        ),
        Err("economic State reconciliation failed (Unauthorized)".to_owned())
    );
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    (state, terms)
}

pub(super) fn at(state: &State, height: u64) -> StateBlock<'_> {
    let header = BlockHeader::new(
        std::num::NonZeroU64::new(height).unwrap(),
        state.view().latest_block_hash(),
        None,
        height * 1_000,
        0,
    );
    state.block(header)
}

pub(super) fn dispatch(
    state: &State,
    height: u64,
    signer: &AccountId,
    op: &OperationV1,
) -> Execution<()> {
    let instruction: InstructionBox = ExecuteEconomicOperationV1::new(op).unwrap().into();
    let mut block = at(state, height);
    let mut tx = block.transaction_for_callback_testing();
    instruction.execute(signer, &mut tx)?;
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    Ok(())
}

fn check_balances(
    world: &impl WorldReadOnly,
    m: &MandateV1,
    expected: &BTreeMap<AccountId, u64>,
    totals: TotalsV1,
) {
    let amount = |n| units(n, m.currency.scale);
    let supply = 2_420 + totals.issued - totals.retired;
    assert_eq!(expected.values().sum::<u64>() + totals.custody, supply);
    assert_eq!(
        world
            .asset_definition(&m.currency.asset)
            .unwrap()
            .total_quantity(),
        &amount(supply)
    );
    for owner in (1..=16).map(actor).chain(std::iter::once(m.custody())) {
        // Track any unrelated funds at the same address outside the journal.
        let mut n = expected.get(&owner).copied().unwrap_or(0);
        if owner == m.custody() {
            n += totals.custody;
        }
        let id = AssetId::new(m.currency.asset.clone(), owner);
        let balance: Option<Quantity> = world.assets().get(&id).map(|v| v.as_ref().clone());
        assert_eq!(balance, (n != 0).then(|| amount(n)), "{id}");
    }
}

fn facility_op(m: &MandateV1, n: u8, prior: u64, action: ActionV1) -> OperationV1 {
    OperationV1 {
        facility: m.facility,
        mandate: m.id().unwrap(),
        business: m.facility,
        operation: [n; 32],
        prior,
        action,
    }
}

#[test]
fn i18_failed_transaction_returns_the_debit_and_discards_every_new_index() {
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let fund = facility_op(&m, 200, 0, ActionV1::FundAdministration);
    let instruction: InstructionBox = ExecuteEconomicOperationV1::new(&fund).unwrap().into();
    assert_eq!(
        dispatch(&state, 10, &actor(2), &fund),
        Err(refusal(R::Unauthorized))
    );
    {
        let mut block = at(&state, 10);
        let mut tx = block.transaction_for_callback_testing();
        instruction.clone().execute(&m.manager, &mut tx).unwrap();
        assert!(has_live(&tx.world));
        assert!(retained_account(&tx.world, &m.manager));
        assert!(receipt(&*tx.world, fund.operation).unwrap().is_some());
        let mut after = opening();
        after.remove(&m.manager);
        check_balances(
            &*tx.world,
            &m,
            &after,
            TotalsV1 {
                custody: 180,
                ..TotalsV1::default()
            },
        );
        // Two instructions in one transaction. The second must fail even before
        // publication of the first, and dropping the transaction rolls both back.
        assert_eq!(
            instruction.execute(&m.manager, &mut tx),
            Err(refusal(R::Duplicate))
        );
        drop(tx);
        // A sibling in the same block must observe the original accounts and
        // balances even before the test discards the containing block.
        let tx = block.transaction();
        assert!(!has_live(&tx.world));
        assert!(!retained_account(&tx.world, &m.manager));
        assert!(tx.world.accounts().get(&m.custody()).is_none());
        assert_eq!(tx.world.economic_records.len(), 4);
        assert!(receipt(&*tx.world, fund.operation).unwrap().is_none());
        check_balances(&*tx.world, &m, &opening(), TotalsV1::default());
    }
    dispatch(&state, 10, &m.manager, &fund).unwrap();
    assert_eq!(
        dispatch(&state, 11, &m.manager, &fund),
        Err(refusal(R::Duplicate))
    );
}

#[test]
fn i18_application_requires_the_bound_origin_before_publication() {
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let fund = facility_op(&m, 200, 0, ActionV1::FundAdministration);
    dispatch(&state, 10, &m.manager, &fund).unwrap();
    let c = order(&m);
    let apply = OperationV1 {
        business: c.order,
        ..facility_op(&m, 201, 0, ActionV1::Apply(c.clone()))
    };
    let id = m.id().unwrap();
    let mut expected = opening();
    expected.remove(&m.manager);
    for corruption in 0..4 {
        let mut block = at(&state, 11);
        let mut tx = block.transaction_for_callback_testing();
        let mut row = reads::MandateSummaryV1::new(&m).unwrap();
        match corruption {
            0 => {
                tx.world.economic_records.remove(key("origin", id));
            }
            other => {
                match other {
                    1 => row.facility = [98; 32],
                    2 => row.mandate = [99; 32],
                    _ => row.outcomes.live = 1,
                }
                tx.world
                    .economic_records
                    .insert(key("origin", id), encode(&row).unwrap());
            }
        }
        assert_eq!(mandate_summary(&*tx.world, id), Err(R::Evidence));
        let instruction: InstructionBox = ExecuteEconomicOperationV1::new(&apply).unwrap().into();
        assert_eq!(
            instruction.execute(&c.producer, &mut tx),
            Err(refusal(R::Evidence))
        );
        assert!(receipt(&*tx.world, apply.operation).unwrap().is_none());
        assert!(order_status(&*tx.world, c.order, 11).unwrap().is_none());
        assert!(tx.world.economic_records.get(&due_key(&c)).is_none());
        let before = receipt(&*tx.world, fund.operation).unwrap().unwrap().totals;
        check_balances(&*tx.world, &m, &expected, before);
    }
    // Discarded overlays must not consume the operation or duplicate a filing.
    dispatch(&state, 11, &c.producer, &apply).unwrap();
    let view = state.view();
    let counts = mandate_summary(view.world(), id).unwrap().unwrap().outcomes;
    assert_eq!((counts.filed, counts.live), (1, 1));
}

#[test]
fn custody_requires_the_exact_facility_and_covers_every_recorded_unit() {
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let fund = facility_op(&m, 200, 0, ActionV1::FundAdministration);
    let vault = AssetId::new(m.currency.asset.clone(), m.custody());
    {
        let mut block = at(&state, 10);
        let mut tx = block.transaction_for_callback_testing();
        tx.world.economic_records.insert(
            key("custody", digest(&m.custody()).unwrap()),
            encode(&[99_u8; 32]).unwrap(),
        );
        assert!(matches!(prepare(&tx, &m.manager, &fund), Err(R::Evidence)));
        assert!(receipt(&*tx.world, fund.operation).unwrap().is_none());
    }
    dispatch(&state, 10, &m.manager, &fund).unwrap();
    let mut block = at(&state, 11);
    let mut tx = block.transaction_for_callback_testing();
    assert!(
        Transfer::asset_quantity(vault.clone(), 1_u32, m.manager.clone())
            .execute(&m.manager, &mut tx)
            .is_err()
    );
    assert!(
        Burn::asset_quantity(1_u32, vault.clone())
            .execute(&m.manager, &mut tx)
            .is_err()
    );
    assert_eq!(custody_balance(&*tx.world, &m), units(180, 0));
    assert!(tx.world.remove_asset_and_metadata(&vault).is_some());
    let apply = OperationV1 {
        business: order(&m).order,
        ..facility_op(&m, 201, 0, ActionV1::Apply(order(&m)))
    };
    assert!(matches!(prepare(&tx, &actor(6), &apply), Err(R::Evidence)));
    assert!(receipt(&*tx.world, apply.operation).unwrap().is_none());
}

#[test]
fn servicing_remains_executable_without_admitting_new_custody() {
    use crate::runtime::obligations::{Step, step};
    use ActionV1 as Action;
    use civic::{CivicActionV1 as Civic, ServiceActionV1 as Service};
    use guidance::SettlementChangeV1::{Cancel, Consent, Finalize};
    use iroha_data_model::runtime::definition::{RestrictionEntryV1, RestrictionV1};

    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let c = order(&m);
    let instruction = |action| -> InstructionBox {
        let mut op = facility_op(&m, 202, 1, action);
        if !matches!(
            op.action,
            Action::Civic(_) | Action::FundAdministration | Action::CloseAdministration
        ) {
            op.business = c.order;
        }
        ExecuteEconomicOperationV1::new(&op).unwrap().into()
    };
    {
        let mut block = at(&state, 10);
        let tx = block.transaction();
        assert_eq!(step(&instruction(Action::Expire), &tx.world), None);
    }
    dispatch(
        &state,
        10,
        &m.manager,
        &facility_op(&m, 200, 0, Action::FundAdministration),
    )
    .unwrap();
    {
        // The live administration reserve alone cannot authorize continuation.
        let mut block = at(&state, 11);
        let tx = block.transaction();
        assert_eq!(
            step(
                &instruction(outside(40, Consent { terms: [41; 32] })),
                &tx.world
            ),
            None
        );
    }
    let apply = OperationV1 {
        business: c.order,
        ..facility_op(&m, 201, 0, Action::Apply(c.clone()))
    };
    dispatch(&state, 11, &c.producer, &apply).unwrap();
    let mut block = at(&state, 12);
    let mut tx = block.transaction();
    let selected = tx.world.runtime_selection().clone();
    let bound = selected
        .bindings
        .iter()
        .find(|b| b.wire_id == ExecuteEconomicOperationV1::WIRE_ID)
        .unwrap();
    let civic = |action: Civic| Action::Civic(frame(&action).expect("civic action"));
    // One action exceeds a kilobyte: keep the table on the heap.
    for (action, expected) in vec![
        (Action::FundAdministration, None),
        (civic(Civic::Subscribe(1)), None),
        (civic(Civic::FundInvestigations(30)), None),
        (civic(Civic::Service(Service::Fund)), None),
        (civic(Civic::Service(Service::Enroll)), None),
        (Action::Civic(vec![1, 2]), None),
        (Action::Subscribe, Some(Step::Continue)),
        (Action::Deposit, Some(Step::Continue)),
        (
            outside(40, Consent { terms: [41; 32] }),
            Some(Step::Continue),
        ),
        (outside(41, pledge(70, 60, 6400)), Some(Step::Continue)),
        (outside(42, Finalize), Some(Step::Continue)),
        (outside(43, Cancel), Some(Step::Complete)),
        (Action::Refuse([9; 32]), Some(Step::Complete)),
        (Action::Release([10; 32]), Some(Step::Complete)),
        (Action::CloseAdministration, Some(Step::Complete)),
        (Action::Expire, Some(Step::Complete)),
        (Action::Repay(1), Some(Step::Complete)),
        (Action::WaiveFee(1), Some(Step::Complete)),
        (
            Action::Dispute {
                claim: [5; 32],
                objection: [6; 32],
            },
            Some(Step::Complete),
        ),
        (
            Action::Recover {
                loss: [7; 32],
                amount: 2,
            },
            Some(Step::Complete),
        ),
        (
            civic(Civic::ReturnSubscription(m.manager.clone())),
            Some(Step::Complete),
        ),
        (
            civic(Civic::ReleasePersonalBond(m.manager.clone())),
            Some(Step::Complete),
        ),
        (civic(Civic::Service(Service::Refund)), Some(Step::Complete)),
    ] {
        let request = instruction(action);
        assert_eq!(step(&request, &tx.world), expected);
        for (restriction, allowed) in [
            (RestrictionV1::Disabled(13), true),
            (RestrictionV1::Deprecated(12), true),
            (RestrictionV1::AdmissionClosed(12), expected.is_some()),
            (
                RestrictionV1::CompletionOnly(12),
                expected == Some(Step::Complete),
            ),
            (RestrictionV1::Disabled(12), false),
        ] {
            // The classifier must see the very same restricted selection as
            // native execution. Either side of the binding can block a step.
            for definition in [bound.interface, bound.implementation] {
                tx.world.runtime_selection.get_mut().restrictions = vec![RestrictionEntryV1 {
                    definition,
                    restriction,
                }];
                let resolved = crate::runtime::resolve_executing(&tx, &request);
                let result = if allowed {
                    Ok(Some(bound.implementation))
                } else {
                    Err(RuntimeRejectionV1::DefinitionRestricted {
                        definition,
                        restriction,
                    }
                    .into())
                };
                assert_eq!(resolved, result, "{request:?} {restriction:?}");
            }
        }
        *tx.world.runtime_selection.get_mut() = selected.clone();
    }
}

#[test]
fn i18_unavailable_productive_mint_refuses_intake_but_preserves_refunds() {
    for mode in [
        Mintable::Not,
        Mintable::Once,
        Mintable::limited_from_u32(2).unwrap(),
    ] {
        let (state, m) = fixture(productive(), mode);
        let fund = facility_op(&m, 200, 0, ActionV1::FundAdministration);
        dispatch(&state, 10, &m.manager, &fund).unwrap();
        let observe = facility_op(&m, 201, 1, ActionV1::Observe(observation(&m)));
        dispatch(&state, 10, &m.publisher, &observe).unwrap();
        let c = order(&m);
        let mut apply = facility_op(&m, 202, 0, ActionV1::Apply(c.clone()));
        apply.business = c.order;
        assert_eq!(
            dispatch(&state, 11, &c.producer, &apply),
            Err(refusal(R::Currency))
        );
        {
            let view = state.view();
            let world = view.world();
            assert!(receipt(world, apply.operation).unwrap().is_none());
            assert!(order_status(world, c.order, 11).unwrap().is_none());
            assert!(world.economic_records().get(&due_key(&c)).is_none());
            assert_eq!(
                world
                    .asset_definition(&m.currency.asset)
                    .unwrap()
                    .mintable(),
                mode
            );
        }
        let refund = facility_op(&m, 203, 2, ActionV1::CloseAdministration);
        dispatch(&state, m.expires + 1, &m.manager, &refund).unwrap();
        let view = state.view();
        let world = view.world();
        let totals = receipt(world, refund.operation).unwrap().unwrap().totals;
        assert_eq!(totals, TotalsV1::default());
        check_balances(world, &m, &opening(), totals);
    }
}

#[test]
fn i18_selected_funded_lifecycle_matches_real_balances_and_replays_every_receipt() {
    lifecycle(Trial::Subscribed);
}

#[test]
fn i18_selected_productive_draws_issue_network_xor_and_repayment_retires_it() {
    lifecycle(Trial::Repaid);
}

#[test]
fn i18_selected_write_off_retires_only_protection_then_late_recoveries() {
    lifecycle(Trial::Recovered);
}

#[test]
fn i18_subscribed_loss_returns_protection_and_recoveries_without_sweeping_surplus() {
    lifecycle(Trial::SubscribedRecovery);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Trial {
    Subscribed,
    SubscribedRecovery,
    Repaid,
    Recovered,
}

fn check_supply(
    trial: Trial,
    action: &ActionV1,
    before: TotalsV1,
    receipt: &FacilityReceiptV1,
    supplier: &AccountId,
    legs: &[Cash],
) {
    let t = receipt.totals;
    if matches!(trial, Trial::Subscribed | Trial::SubscribedRecovery) {
        assert_eq!((t.issued, t.retired), (0, 0));
        assert!(
            !legs
                .iter()
                .any(|leg| matches!(leg, Cash::Issue(..) | Cash::Retire(_)))
        );
        match action {
            ActionV1::WriteOff(_) => {
                assert_eq!(receipt.stage, StageV1::Impaired);
                assert_eq!(legs, [Cash::Pay(actor(11), 200)]);
                assert_eq!(
                    (t.returned, t.realized, t.recovered, t.fees),
                    (200, 600, 0, 0)
                );
            }
            ActionV1::Recover { .. } => {
                assert_eq!(legs, [Cash::Lock(300), Cash::Pay(actor(11), 300)]);
                assert_eq!(
                    (t.returned, t.recovered, t.fees),
                    (before.returned + 300, before.recovered + 300, 0)
                );
            }
            _ => {}
        }
        return;
    }
    let (issued, retired) = match action {
        ActionV1::Release(claim) => {
            let n = if *claim == [10; 32] { 500 } else { 300 };
            assert_eq!(legs, [Cash::Issue(supplier.clone(), n)]);
            (before.issued + n, 0)
        }
        ActionV1::Repay(_) => {
            assert_eq!(
                legs,
                [
                    Cash::Lock(800),
                    Cash::Retire(800),
                    Cash::Refund(actor(11), 200)
                ]
            );
            (800, 800)
        }
        ActionV1::WriteOff(_) => {
            assert_eq!(receipt.stage, StageV1::Impaired);
            assert_eq!(
                (t.realized, t.recovered, t.outstanding, t.at_risk, t.fees),
                (600, 0, 0, 0, 0)
            );
            (800, 200)
        }
        ActionV1::Recover { .. } => {
            assert_eq!(legs, [Cash::Lock(300), Cash::Retire(300)]);
            assert_eq!(
                (t.realized, t.recovered, t.fees),
                (600, before.recovered + 300, 0)
            );
            assert_eq!(
                receipt.stage,
                if t.recovered == 600 {
                    StageV1::Closed
                } else {
                    StageV1::Impaired
                }
            );
            (800, before.retired + 300)
        }
        _ => {
            assert!(
                !legs
                    .iter()
                    .any(|leg| matches!(leg, Cash::Issue(..) | Cash::Retire(_)))
            );
            (before.issued, before.retired)
        }
    };
    assert_eq!((t.issued, t.retired), (issued, retired));
}

fn lifecycle(trial: Trial) {
    let issued = matches!(trial, Trial::Repaid | Trial::Recovered);
    let defaulted = matches!(trial, Trial::SubscribedRecovery | Trial::Recovered);
    let surplus = u64::from(trial == Trial::SubscribedRecovery);
    let (state, m) = if issued {
        fixture(productive(), Mintable::Infinitely)
    } else {
        fixture(sample_mandate(), Mintable::Not)
    };
    let mut pilot = Pilot::boats(m.clone());
    pilot.release_all();
    if defaulted {
        pilot.step(1, 151, ActionV1::Workout([1; 32])).unwrap();
        pilot
            .step(
                3,
                152,
                ActionV1::WriteOff(RecoveryV1 {
                    outstanding: 800,
                    protected: 200,
                    valuation: [2; 32],
                }),
            )
            .unwrap();
        let loss = [pilot.number; 32];
        for h in [m.expires + 2, m.expires + 3] {
            pilot
                .step(7, h, ActionV1::Recover { loss, amount: 300 })
                .unwrap();
        }
    } else {
        pilot.step(7, 60, ActionV1::Repay(800)).unwrap();
        pilot.step(7, 61, ActionV1::PayFee).unwrap();
    }
    let c = &pilot.loan.c;
    let fund = facility_op(&m, 200, 0, ActionV1::FundAdministration);
    let mut apply = facility_op(&m, 201, 0, ActionV1::Apply(c.clone()));
    apply.business = c.order;
    assert_eq!(
        dispatch(&state, 10, &c.producer, &apply),
        Err(refusal(R::Closed))
    );
    let mut stream = vec![(m.manager.clone(), 10, fund, vec![Cash::Lock(180)])];
    if issued {
        let observe = facility_op(&m, 203, 1, ActionV1::Observe(observation(&m)));
        stream.push((m.publisher.clone(), 10, observe, vec![]));
    }
    stream.push((c.producer.clone(), 11, apply, vec![]));
    for (signer, height, mut request, legs) in pilot.history {
        // The isolated reducer starts after Apply. The State journal includes it.
        request.prior += 1;
        stream.push((signer, height, request, legs));
    }
    let close = facility_op(
        &m,
        202,
        if issued { 2 } else { 1 },
        ActionV1::CloseAdministration,
    );
    let end = m.expires + 4;
    stream.push((
        c.inspector.clone(),
        end,
        close.clone(),
        vec![Cash::Refund(m.manager.clone(), 180)],
    ));
    let mut expected = opening();
    let mut replay = journal::Replay::new(&m, 9).unwrap();
    for (signer, height, op, legs) in stream {
        if surplus > 0 && matches!(op.action, ActionV1::Apply(_)) {
            // The buyer sends an extra unit after administration opens. It
            // cannot cover a loss, become a payment, or leave at sunset.
            let mut block = at(&state, height);
            let mut tx = block.transaction_for_callback_testing();
            let asset = AssetId::new(m.currency.asset.clone(), c.buyer.clone());
            Transfer::asset_quantity(asset, surplus, m.custody())
                .execute(&c.buyer, &mut tx)
                .unwrap();
            tx.apply();
            block.commit_world_overlay_for_testing().unwrap();
            *expected.get_mut(&c.buyer).unwrap() -= surplus;
            expected.insert(m.custody(), surplus);
        }
        if matches!(op.action, ActionV1::Repay(_)) {
            // The producer is a lawful payer but spent its entire balance on
            // materials. A failed asset debit must leave the same receipt ID free.
            {
                let mut block = at(&state, height);
                let tx = block.transaction();
                assert_eq!(prepare(&tx, &c.producer, &op).unwrap().cash, legs);
            }
            let empty = AssetId::new(m.currency.asset.clone(), c.producer.clone());
            assert_eq!(
                dispatch(&state, height, &c.producer, &op),
                Err(Error::Find(FindError::Asset(empty.into())))
            );
            let view = state.view();
            let world = view.world();
            assert!(receipt(world, op.operation).unwrap().is_none());
            assert_eq!(
                read::<Book>(world, "book", m.facility).unwrap().as_ref(),
                Some(&replay.book)
            );
            check_balances(world, &m, &expected, replay.book.totals);
        }
        if let ActionV1::Recover { loss, .. } = &op.action {
            // The administrator's claim cannot be withdrawn at sunset while
            // even one recovery remains open. A wrong loss ID or excess amount
            // cannot debit this payer, consume a receipt or close the book.
            assert_eq!(
                dispatch(&state, height - 1, &m.manager, &close),
                Err(refusal(R::Pending))
            );
            let mut bad = op.clone();
            bad.action = if replay.book.totals.recovered == 0 {
                ActionV1::Recover {
                    loss: [199; 32],
                    amount: 300,
                }
            } else {
                ActionV1::Recover {
                    loss: *loss,
                    amount: 301,
                }
            };
            assert_eq!(
                dispatch(&state, height, &signer, &bad),
                Err(refusal(R::Limit))
            );
            let view = state.view();
            assert!(receipt(view.world(), close.operation).unwrap().is_none());
            assert!(receipt(view.world(), op.operation).unwrap().is_none());
            check_balances(view.world(), &m, &expected, replay.book.totals);
        }
        dispatch(&state, height, &signer, &op).unwrap();
        let view = state.view();
        let world = view.world();
        let result = receipt(world, op.operation).unwrap().unwrap();
        assert_eq!(result.request, digest(&op).unwrap());
        assert_eq!((result.height, result.revision), (height, op.prior + 1));
        let entry: Entry = decode(
            world
                .economic_records()
                .get(&entry_key(m.facility, replay.book.entries + 1))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(entry.request, op);
        assert_eq!(entry.signer, signer);
        assert_eq!(entry.cash, legs);
        check_supply(
            trial,
            &op.action,
            replay.book.totals,
            &result,
            &c.supplier,
            &legs,
        );
        if matches!(op.action, ActionV1::WriteOff(_)) {
            if issued {
                assert_eq!(legs, [Cash::Retire(200)]);
            }
            let mut inflated = entry.clone();
            inflated.cash = vec![if issued {
                Cash::Retire(800)
            } else {
                Cash::Pay(actor(11), 800)
            }];
            assert_eq!(
                replay.verify(world, state.network_id_ref(), &m, &inflated, &result),
                Err(R::Evidence)
            );
        }
        replay
            .verify(world, state.network_id_ref(), &m, &entry, &result)
            .unwrap();
        assert_eq!(
            read::<Book>(world, "book", m.facility).unwrap().as_ref(),
            Some(&replay.book)
        );
        let mut accounts = restore::Reconciliation::default();
        for order in replay.loans.values() {
            accounts.include(order, &m).unwrap();
        }
        accounts.check(&replay.book).unwrap();
        let row = mandate_summary(world, op.mandate).unwrap().unwrap();
        assert_eq!(Some(&row), replay.origins.get(&op.mandate));
        accounts
            .check_amounts(row.totals, row.outcomes.live, 0, row.funding)
            .unwrap();
        assert_eq!(row.totals.administration, 0);
        assert_eq!(
            row.totals.custody + result.totals.administration,
            result.totals.custody
        );
        assert_eq!(
            row.outcomes.impaired,
            u64::from(replay.loans.values().any(|l| l.stage == StageV1::Impaired))
        );
        for leg in legs {
            match leg {
                Cash::Lock(n) => *expected.get_mut(&signer).unwrap() -= n,
                Cash::Pay(to, n)
                | Cash::Advance(to, n)
                | Cash::Refund(to, n)
                | Cash::Issue(to, n) => {
                    *expected.entry(to).or_default() += n;
                }
                Cash::Retire(_) => (),
                Cash::Reserved(..) => panic!("unrestricted order cannot withhold a payout"),
            }
        }
        check_balances(world, &m, &expected, result.totals);
    }
    let view = state.view();
    let world = view.world();
    let status = order_status(world, c.order, end).unwrap().unwrap();
    assert_eq!(status.stage, StageV1::Closed);
    let row = mandate_summary(world, c.mandate).unwrap().unwrap();
    assert_eq!(row.outcomes.filed, 1);
    assert_eq!(row.outcomes.live, 0);
    assert_eq!(row.outcomes.repaid, u64::from(!defaulted));
    assert_eq!(row.outcomes.recovered, u64::from(defaulted));
    let fee = if defaulted { 0 } else { 40 };
    assert_eq!(
        (status.fees_paid, status.outstanding, status.arrears),
        (fee, 0, 0)
    );
    let (_, _, totals, _, exposure) = summary(world, m.facility).unwrap().unwrap();
    assert_eq!(
        (totals.released, totals.returned, totals.fees),
        (800, if issued { 0 } else { 800 }, fee)
    );
    let gross = if issued { 800 } else { 0 };
    let loss = if defaulted { 600 } else { 0 };
    assert_eq!((totals.issued, totals.retired), (gross, gross));
    assert_eq!((totals.realized, totals.recovered), (loss, loss));
    assert_eq!((status.lost, status.recovered), (loss, loss));
    assert_eq!(
        (exposure.live_orders, totals.administration, totals.custody),
        (0, 0, 0)
    );
    check_balances(
        world,
        &m,
        &BTreeMap::from([
            (m.manager.clone(), 180),
            (c.supplier.clone(), 1_200),
            (c.buyer.clone(), if defaulted { 240 - surplus } else { 0 }),
            (m.custody(), surplus),
            (actor(11), if loss != 0 { 800 } else { 1_040 }),
        ]),
        totals,
    );
    let rows = world.economic_records();
    assert!(rows.get(&due_key(c)).is_none());
    assert!(rows.get(&"live".to_owned()).is_none());
    assert!(
        rows.get(&key("asset", digest(&m.currency.asset).unwrap()))
            .is_none()
    );
    assert!(!rows.iter().any(|(name, _)| name.starts_with("party/")));
    for name in encumbrances(c) {
        assert_eq!(decode::<Id>(rows.get(&name).unwrap()).unwrap(), c.order);
    }
    assert!(validate_restore(world, state.network_id_ref(), end, Some(end * 1_000)).is_err());
}

/// Set or lift one account's receiving limit under the asset owner's authority.
pub(super) fn limit_holding(
    state: &State,
    height: u64,
    m: &MandateV1,
    owner: u8,
    most: Option<u64>,
) {
    use iroha_data_model::isi::asset_transfer_control::SetAssetHoldingLimit;
    let mut block = at(state, height);
    let mut tx = block.transaction_for_callback_testing();
    SetAssetHoldingLimit::new(
        actor(owner),
        m.currency.asset.clone(),
        most.map(|n| units(n, m.currency.scale)),
    )
    .execute(&actor(10), &mut tx)
    .unwrap();
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
}

/// Open administration, file the pilot's order and replay all but its last request.
pub(super) fn replay_to_last(
    state: &State,
    m: &MandateV1,
    pilot: &Pilot,
) -> (AccountId, u64, OperationV1) {
    let fund = facility_op(m, 200, 0, ActionV1::FundAdministration);
    dispatch(state, 10, &m.manager, &fund).unwrap();
    let c = &pilot.loan.c;
    let apply = OperationV1 {
        business: c.order,
        ..facility_op(m, 201, 0, ActionV1::Apply(c.clone()))
    };
    dispatch(state, 11, &c.producer, &apply).unwrap();
    let (last, earlier) = pilot.history.split_last().unwrap();
    let filed = |(signer, height, request, _): &(AccountId, u64, OperationV1, Vec<Cash>)| {
        let mut request = request.clone();
        // The isolated reducer starts after Apply. The State journal includes it.
        request.prior += 1;
        (signer.clone(), *height, request)
    };
    for step in earlier {
        let (signer, height, request) = filed(step);
        dispatch(state, height, &signer, &request).unwrap();
    }
    filed(last)
}

#[test]
fn i17_a_payer_at_its_receiving_limit_cannot_hold_the_other_refunds() {
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let mut pilot = Pilot::new(m.clone());
    pilot.select();
    pilot.step(1, 20, ActionV1::Reserve).unwrap();
    for payer in [6, 7] {
        pilot.step(payer, 21, ActionV1::Deposit).unwrap();
    }
    assert_eq!(
        pilot.step(8, 51, ActionV1::Expire).unwrap(),
        [
            Cash::Refund(actor(11), 800),
            Cash::Refund(actor(6), 200),
            Cash::Refund(actor(7), 200),
            Cash::Refund(actor(11), 200)
        ]
    );
    let (signer, height, expire) = replay_to_last(&state, &m, &pilot);
    // The buyer has 640 left of its 840 and the provider locked its entire
    // balance. Neither can receive anything more as an ordinary payment.
    limit_holding(&state, height, &m, 7, Some(640));
    limit_holding(&state, height, &m, 11, Some(0));
    {
        let mut block = at(&state, height);
        let mut tx = block.transaction_for_callback_testing();
        let from = AssetId::new(m.currency.asset.clone(), actor(13));
        assert!(
            Transfer::asset_quantity(from, 1_u64, actor(7))
                .execute(&actor(13), &mut tx)
                .is_err()
        );
    }
    dispatch(&state, height, &signer, &expire).unwrap();
    let mut expected = opening();
    *expected.get_mut(&actor(1)).unwrap() -= 180;
    // Even refunds obey the receiving limit. Keep the entire blocked
    // balance in escrow while returning the unaffected producer's 200.
    *expected.get_mut(&actor(7)).unwrap() -= 200;
    *expected.get_mut(&actor(11)).unwrap() -= 1_000;
    {
        let view = state.view();
        let result = receipt(view.world(), expire.operation).unwrap().unwrap();
        assert_eq!(result.stage, StageV1::Closed);
        assert_eq!(result.totals.custody, 180 + 200 + 1_000);
        assert_eq!(result.totals.reserved_payouts, 1_200);
        check_balances(view.world(), &m, &expected, result.totals);
        for (i, n) in [(6, 0), (7, 200), (11, 1_000)] {
            assert_eq!(claimable(view.world(), m.facility, &actor(i)), Ok(n));
        }
    }
    reserved::check_replay(&state, &m);
    // A second payee's balance cannot make the buyer's overclaim valid.
    limit_holding(&state, height + 1, &m, 7, None);
    let claim = |n| facility_op(&m, 202, 1, ActionV1::ClaimReserved(n));
    assert_eq!(
        dispatch(&state, height + 1, &actor(7), &claim(201)),
        Err(refusal(R::Limit))
    );
    dispatch(&state, height + 1, &actor(7), &claim(200)).unwrap();
    *expected.get_mut(&actor(7)).unwrap() += 200;
    let view = state.view();
    let result = receipt(view.world(), claim(200).operation)
        .unwrap()
        .unwrap();
    assert_eq!(result.totals.reserved_payouts, 1_000);
    assert_eq!(claimable(view.world(), m.facility, &actor(7)), Ok(0));
    assert_eq!(claimable(view.world(), m.facility, &actor(11)), Ok(1_000));
    check_balances(view.world(), &m, &expected, result.totals);
}

#[test]
fn blocked_provider_can_still_receive_repayment_and_fee_in_reserve() {
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let mut pilot = Pilot::boats(m.clone());
    pilot.release_all();
    pilot.step(7, 60, ActionV1::Repay(300)).unwrap();
    let (payer, height, partial) = replay_to_last(&state, &m, &pilot);
    limit_holding(&state, height, &m, 11, Some(0));
    dispatch(&state, height, &payer, &partial).unwrap();
    {
        let view = state.view();
        let result = receipt(view.world(), partial.operation).unwrap().unwrap();
        assert_eq!(result.totals.outstanding, 500);
        assert_eq!(result.totals.custody, 180 + 200 + 300);
        assert_eq!(result.totals.reserved_payouts, 300);
        assert_eq!(claimable(view.world(), m.facility, &actor(11)), Ok(300));
        check_balances(
            view.world(),
            &m,
            &BTreeMap::from([(actor(7), 540), (actor(8), 1_200)]),
            result.totals,
        );
    }
    let finish = OperationV1 {
        operation: [202; 32],
        prior: partial.prior + 1,
        action: ActionV1::Repay(500),
        ..partial
    };
    dispatch(&state, 61, &payer, &finish).unwrap();
    let fee = OperationV1 {
        operation: [203; 32],
        prior: finish.prior + 1,
        action: ActionV1::PayFee,
        ..finish
    };
    dispatch(&state, 62, &payer, &fee).unwrap();
    {
        let view = state.view();
        let result = receipt(view.world(), fee.operation).unwrap().unwrap();
        assert_eq!(result.stage, StageV1::Closed);
        let t = result.totals;
        assert_eq!((t.outstanding, t.returned, t.fees), (0, 800, 40));
        assert_eq!((t.custody, t.reserved_payouts), (1_220, 1_040));
        assert_eq!(claimable(view.world(), m.facility, &actor(11)), Ok(1_040));
        check_balances(view.world(), &m, &BTreeMap::from([(actor(8), 1_200)]), t);
    }
    reserved::claim_after_sunset(&state, &m);
}

#[test]
fn a_supplier_payment_still_obeys_the_receiving_limit() {
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let mut pilot = Pilot::new(m.clone());
    pilot.start();
    pilot.prove(10, 30);
    assert_eq!(
        pilot.step(1, 30, ActionV1::Release([10; 32])).unwrap(),
        [Cash::Pay(actor(8), 500)]
    );
    let (signer, height, release) = replay_to_last(&state, &m, &pilot);
    // The supplier already holds the 400 paid when work started.
    limit_holding(&state, height, &m, 8, Some(400));
    let before = summary(state.view().world(), m.facility).unwrap().unwrap();
    assert!(dispatch(&state, height, &signer, &release).is_err());
    assert_eq!(
        claimable(state.view().world(), m.facility, &actor(8)),
        Ok(0)
    );
    assert_eq!(summary(state.view().world(), m.facility), Ok(Some(before)));
    assert!(
        receipt(state.view().world(), release.operation)
            .unwrap()
            .is_none()
    );
    limit_holding(&state, height, &m, 8, None);
    dispatch(&state, height, &signer, &release).unwrap();
}
