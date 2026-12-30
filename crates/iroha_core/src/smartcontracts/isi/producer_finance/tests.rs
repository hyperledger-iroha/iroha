//! Article 18 candidate transitions. All balances start in minor units.
//! These tests cannot supply a binding Parliament certificate.
use super::*;
use iroha_crypto::{Algorithm, KeyPair};

fn actor(i: u8) -> AccountId {
    AccountId::new(
        KeyPair::from_seed(vec![i; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

pub(super) fn order(m: &MandateV1) -> CommitmentV1 {
    let mut providers = vec![actor(11), actor(12)];
    providers.sort();
    CommitmentV1 {
        mandate: m.id().unwrap(),
        order: [101; 32],
        title: [102; 32],
        cluster: [103; 32],
        producer: actor(6),
        buyer: actor(7),
        supplier: actor(8),
        inspector: actor(9),
        groups: [[103; 32], [104; 32], [105; 32], [106; 32]],
        currency: m.currency.clone(),
        purpose: m.purpose,
        terms: [107; 32],
        rights: [108; 32],
        comparison: [109; 32],
        quote_until: 15,
        title_until: 80,
        days: 105,
        due: 150,
        own: 200,
        deposits: 200,
        principal: 800,
        dealer: 600,
        providers,
        service_provider: actor(11),
        schedule: vec![
            ClaimV1 {
                id: [10; 32],
                condition: [110; 32],
                amount: 500,
                earliest: 30,
                deadline: 50,
            },
            ClaimV1 {
                id: [11; 32],
                condition: [111; 32],
                amount: 300,
                earliest: 40,
                deadline: 80,
            },
        ],
    }
}

#[test]
fn i18_loss_room_is_checked_before_work() {
    for (room, expected) in [(599, Err(RefusalV1::Limit)), (600, Ok(()))] {
        let mut m = sample_mandate();
        m.limits.loss = room;
        let mut book = Book::new(&m).unwrap();
        let c = order(&m);
        assert_eq!(book.reserve(&m, &c, 200, 20), expected);
        if expected.is_ok() {
            assert_eq!(
                (book.totals.at_risk, book.totals.undrawn, book.totals.issued),
                (600, 800, 0)
            );
        }
    }
}

#[test]
fn i10_days_title_and_schedule_are_frozen() {
    let m = sample_mandate();
    let mut c = order(&m);
    for days in [90, 91, 105, 180, 181] {
        c.days = days;
        assert_eq!(c.validate(&m).is_ok(), days <= 180);
    }
    c.days = 105;
    c.schedule[1].id = c.schedule[0].id;
    assert_eq!(c.validate(&m), Err(RefusalV1::Duplicate));
    c.schedule.clear();
    assert_eq!(c.validate(&m), Err(RefusalV1::InvalidTerms));
}

use crate::{
    kura::Kura,
    query::store::LiveQueryStore,
    smartcontracts::isi::domain::monetary_test_support,
    state::{State, World, parameter_cell_block_for_testing, set_parameter_cell_for_testing},
    sumeragi::{lanes::routing, test_chain::crypto_fixture_policy},
};
use iroha_crypto::Hash;
use iroha_data_model::{
    account::Account,
    asset::{Asset, AssetDefinition, AssetDefinitionId},
    block::{BlockHeader, consensus::SumeragiRootScope},
    nexus::AxtAssetIncarnationV1,
    prelude::{Domain, Registrable as _, Transfer},
};
use iroha_model_base::domain::DomainId;
use iroha_primitives::numeric::NumericSpec;
use std::num::NonZeroU64;

fn ledger(m: &MandateV1) -> State {
    let domain = DomainId::try_new("island", "universal").unwrap();
    let asset = m.currency.asset.clone();
    let mut world = World::with_assets(
        [Domain::new(domain.clone()).build(&m.manager)],
        (1..=12).map(|i| Account::new(actor(i)).build(&actor(i))),
        [AssetDefinition::new(
            asset.clone(),
            "Shell",
            NumericSpec::fractional(m.currency.scale),
            AssetBalancePolicy::Global,
            Some(domain),
        )
        .build(&m.manager)],
        (1..=12).map(|i| {
            Asset::new(
                AssetId::new(asset.clone(), actor(i)),
                Quantity::from(10_000_u64),
            )
        }),
        [],
    );
    monetary_test_support::install(&mut world);
    world
        .set_parameter_for_testing(crypto_fixture_policy().into_parameter().unwrap())
        .unwrap();
    world.axt_asset_incarnations.insert(
        asset,
        AxtAssetIncarnationV1::try_from_bytes(*Hash::new(b"shell").as_ref()).unwrap(),
    );
    let mut parameters = parameter_cell_block_for_testing(&world).unwrap();
    set_parameter_cell_for_testing(
        &mut parameters,
        routing::test_support::metadata(SumeragiRootScope::Global),
        world.sccp_committee_generations.allocation_budget(),
    )
    .unwrap();
    parameters.commit();
    State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    )
}

fn block(
    state: &State,
    h: u64,
    step: impl FnOnce(&mut StateTransaction<'_, '_>) -> Execution,
) -> Execution {
    let header = BlockHeader::new(
        NonZeroU64::new(h).unwrap(),
        state.view().latest_block_hash(),
        None,
        h * 1000,
        0,
    );
    let mut block = state.block(header);
    let mut tx = block.transaction_for_fastpq_protocol_testing();
    step(&mut tx)?;
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    Ok(())
}
fn authorization(m: &MandateV1, action: EconomicActionV1) -> AuthorizationV1 {
    AuthorizationV1 {
        root: m.root,
        facility: m.facility,
        sequence: m.sequence,
        mandate: m.id().unwrap(),
        predecessor: m.predecessor,
        action,
        certificate: [42; 32],
        activated_at: 10,
    }
}
fn command(
    m: &MandateV1,
    business: Id,
    prior: u64,
    i: u8,
    action: ActionV1,
) -> ExecuteEconomicOperationV1 {
    ExecuteEconomicOperationV1::new(&OperationV1 {
        facility: m.facility,
        mandate: m.id().unwrap(),
        business,
        operation: [i; 32],
        prior,
        action,
    })
    .unwrap()
}
fn select(state: &State) {
    runtime::activate_additions_for_testing(
        &state.world,
        runtime::catalog::additions::PARLIAMENT_ECONOMICS.module,
    )
    .unwrap();
}
fn asset(m: &MandateV1, a: &AccountId) -> AssetId {
    AssetId::new(m.currency.asset.clone(), a.clone())
}

#[test]
fn only_the_selected_owner_can_bind_the_mandate_and_fund_custody_once() {
    let mut m = sample_mandate();
    let state = ledger(&m);
    block(&state, 9, |tx| {
        m.root = *tx.network_id().as_bytes();
        assert_eq!(
            enact(
                &mut tx.world,
                &authorization(&m, EconomicActionV1::Grant),
                &m
            ),
            Err(R::Unauthorized)
        );
        Ok(())
    })
    .unwrap();
    select(&state);
    let custody = asset(&m, &m.custody());
    let fund = command(&m, m.facility, 0, 51, ActionV1::FundAdministration);
    block(&state, 10, |tx| {
        assert!(installed(tx.world.runtime_selection()));
        let mut incomplete = tx.world.runtime_selection().clone();
        incomplete.installed_storage.clear();
        assert!(!installed(&incomplete));
        let mut wrong = m.clone();
        wrong.currency.scale = 2;
        assert_eq!(
            enact(
                &mut tx.world,
                &authorization(&wrong, EconomicActionV1::Grant),
                &wrong
            ),
            Err(R::Currency)
        );
        let mut auth = authorization(&m, EconomicActionV1::Grant);
        auth.certificate = [0; 32];
        assert_eq!(enact(&mut tx.world, &auth, &m), Err(R::Unauthorized));
        assert_eq!(head(&*tx.world, m.facility), Ok(None));
        enact(
            &mut tx.world,
            &authorization(&m, EconomicActionV1::Grant),
            &m,
        )
        .unwrap();
        assert_eq!(
            head(&*tx.world, m.facility).unwrap(),
            Some((1, m.id().unwrap()))
        );
        assert!(!has_obligations(&*tx.world));
        assert!(is_custody_asset(&*tx.world, &custody));
        let other = AssetDefinitionId::derive_from_components(
            DomainId::try_new("island", "universal").unwrap(),
            "other".parse().unwrap(),
        );
        assert!(!is_custody_asset(
            &*tx.world,
            &AssetId::new(other, m.custody())
        ));
        Ok(())
    })
    .unwrap();
    assert!(block(&state, 11, |tx| fund.clone().execute(&m.auditor, tx)).is_err());
    block(&state, 11, |tx| fund.clone().execute(&m.manager, tx)).unwrap();
    assert!(block(&state, 12, |tx| fund.clone().execute(&m.manager, tx)).is_err());
    assert!(
        block(&state, 12, |tx| command(
            &m,
            m.facility,
            1,
            51,
            ActionV1::Expire
        )
        .execute(&m.manager, tx))
        .is_err()
    );
    assert!(
        block(&state, 12, |tx| Transfer::asset_quantity(
            custody.clone(),
            1_u32,
            m.manager.clone()
        )
        .execute(&m.manager, tx))
        .is_err()
    );
    block(&state, 12, |tx| {
        assert!(has_obligations(&*tx.world));
        let receipt: FacilityReceiptV1 = load(&*tx.world, &key("operation", [51; 32])).unwrap();
        assert_eq!((receipt.revision, receipt.totals.custody), (1, 180));
        assert_eq!(balance(&*tx.world, &custody), Quantity::from(180_u64));
        assert_eq!(
            balance(&*tx.world, &asset(&m, &m.manager)),
            Quantity::from(9820_u64)
        );
        let mut suspended = m.clone();
        suspended.sequence = 2;
        suspended.predecessor = Some(m.id().unwrap());
        enact(
            &mut tx.world,
            &authorization(&suspended, EconomicActionV1::Suspend),
            &suspended,
        )
        .unwrap();
        assert_eq!(
            head(&*tx.world, m.facility).unwrap(),
            Some((2, suspended.id().unwrap()))
        );
        assert_eq!(
            current(&*tx.world, m.facility).unwrap().totals,
            receipt.totals
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn subscribed_cash_returns_to_its_owner_on_expiry_and_title_is_discharged() {
    use ActionV1::*;
    let mut m = sample_mandate();
    let state = ledger(&m);
    select(&state);
    block(&state, 10, |tx| {
        m.root = *tx.network_id().as_bytes();
        enact(
            &mut tx.world,
            &authorization(&m, EconomicActionV1::Grant),
            &m,
        )
        .unwrap();
        command(&m, m.facility, 0, 50, FundAdministration).execute(&m.manager, tx)
    })
    .unwrap();
    let c = order(&m);
    let provider = &c.providers[0];
    let mut revision = 0;
    let mut send = |h: u64, actor: &AccountId, action| {
        let request = command(&m, c.order, revision, 60 + revision as u8, action);
        block(&state, h, |tx| request.execute(actor, tx)).unwrap();
        revision += 1;
    };
    send(11, &c.producer, Apply(c.clone()));
    send(
        12,
        provider,
        Quote(QuoteV1 {
            application: digest(&c).unwrap(),
            group: [37; 32],
            dealer: c.dealer,
            protection: 200,
            fee: 40,
            valid_until: 30,
            rights: c.rights,
            evidence: [38; 32],
            fx: None,
        }),
    );
    send(13, &c.providers[1], Refuse([39; 32]));
    send(16, &c.producer, Choose(provider.clone()));
    let loan: Loan = load(state.view().world(), &key("order", c.order)).unwrap();
    let selection = loan.selection().unwrap();
    for (i, actor) in [
        &c.buyer,
        &c.supplier,
        &c.inspector,
        &m.auditor,
        &m.custodian,
    ]
    .into_iter()
    .enumerate()
    {
        send(
            17 + i as u64,
            actor,
            Approve {
                selection,
                evidence: digest(actor).unwrap(),
            },
        );
    }
    send(22, provider, Subscribe);
    send(23, &m.manager, Reserve);
    send(24, &c.producer, Deposit);
    let custody = asset(&m, &m.custody());
    assert_eq!(
        balance(state.view().world(), &custody),
        Quantity::from(1380_u64)
    );
    send(81, &m.manager, Expire);
    let view = state.view();
    let world = view.world();
    let book = current(world, m.facility).unwrap();
    assert_eq!(
        (book.live, book.totals.undrawn, book.totals.at_risk),
        (0, 0, 0)
    );
    for who in [provider, &c.producer] {
        assert_eq!(balance(world, &asset(&m, who)), Quantity::from(10000_u64));
    }
    assert_eq!(balance(world, &custody), Quantity::from(180_u64));
    assert!(vacant(world, &key("title", c.title)).is_ok());
    assert_eq!(
        load::<Id>(world, &key("claim", c.schedule[0].id)).unwrap(),
        c.order
    );
}

#[test]
fn civic_receipts_reconcile_restricted_money_and_refused_transfers_are_retryable() {
    use civic::{AccreditationV1, CivicPolicyV1, CivicReceiptV1, OfficerV1};
    let mut m = sample_mandate();
    let state = ledger(&m);
    select(&state);
    let officer = |n| OfficerV1 {
        account: actor(n),
        group: [n; 32],
    };
    block(&state, 10, |tx| {
        m.root = *tx.network_id().as_bytes();
        let mut reviewers = vec![officer(8), officer(9)];
        reviewers.sort_by(|a, b| a.account.cmp(&b.account));
        m.civic_policy = Some(
            frame(&CivicPolicyV1 {
                escrow: m.custody(),
                registrar: officer(5),
                auditor: officer(6),
                agenda: officer(7),
                reviewers,
                review_quorum: 2,
                threshold: 2,
                filing_interval: 3,
                decision_blocks: 10,
                max_deferrals: 1,
                appeal_blocks: 5,
                investigation_cost: 10,
                procedure: [11; 32],
                experiment: None,
            })
            .unwrap(),
        );
        enact(
            &mut tx.world,
            &authorization(&m, EconomicActionV1::Grant),
            &m,
        )
        .unwrap();
        command(&m, m.facility, 0, 50, ActionV1::FundAdministration).execute(&m.manager, tx)
    })
    .unwrap();
    let row = AccreditationV1 {
        holder: officer(10),
        subject: [33; 32],
        evidence: [22; 32],
        service_eligible: true,
        completed_services: 0,
        delegate: None,
        valid_through: 500,
    };
    let run = |h: u8, id: u8, action: CivicActionV1| {
        let command = command(
            &m,
            m.facility,
            u64::from(h - 10),
            h,
            ActionV1::Civic(frame(&action).unwrap()),
        );
        block(&state, u64::from(h), |tx| command.execute(&actor(id), tx))
    };
    run(11, 5, CivicActionV1::Accredit(row.clone())).unwrap();
    run(12, 6, CivicActionV1::Confirm(row)).unwrap();
    assert!(run(13, 10, CivicActionV1::FundInvestigations(10_001)).is_err());
    assert_eq!(
        current(state.view().world(), m.facility)
            .unwrap()
            .civic_balance,
        0
    );
    run(13, 10, CivicActionV1::FundInvestigations(20)).unwrap();
    let view = state.view();
    let world = view.world();
    let book = current(world, m.facility).unwrap();
    assert_eq!(
        (
            book.totals.custody,
            book.totals.administration,
            book.civic_balance
        ),
        (200, 180, 20)
    );
    let receipt: FacilityReceiptV1 = load(world, &key("operation", [13; 32])).unwrap();
    let nested: CivicReceiptV1 = read_frame(&receipt.civic.unwrap()).unwrap();
    let transfer = nested.transfer.unwrap();
    assert_eq!(
        (transfer.from, transfer.to, transfer.amount),
        (actor(10), m.custody(), 20)
    );
    assert_eq!(
        balance(world, &asset(&m, &m.custody())),
        Quantity::from(200_u64)
    );
}

#[test]
fn economic_execution_refuses_unfunded_authority_and_noncanonical_input() {
    let mut m = sample_mandate();
    let state = ledger(&m);
    select(&state);
    block(&state, 10, |tx| {
        m.root = *tx.network_id().as_bytes();
        m.funding = FundingV1::Purchase;
        assert_eq!(
            enact(
                &mut tx.world,
                &authorization(&m, EconomicActionV1::Grant),
                &m
            ),
            Err(R::Unauthorized)
        );
        m.funding = FundingV1::Subscribed;
        let mut op = command(&m, m.facility, 0, 42, ActionV1::FundAdministration);
        op.payload.push(0);
        assert!(op.execute(&m.manager, tx).is_err());
        let fake = command(
            &m,
            m.facility,
            0,
            42,
            ActionV1::CreateEconomicAttempt {
                proposal: frame(&m).unwrap(),
                attempt_sequence: 1,
            },
        );
        assert!(fake.execute(&m.manager, tx).is_err());
        assert!(tx.world.economic_records.is_empty());
        Ok(())
    })
    .unwrap();
}
