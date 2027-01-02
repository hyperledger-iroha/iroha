//! Counterfactuals use independently reviewed evidence and segregated existing
//! balances. A saving, an extra journey and a sponsored place confer no issue.
use super::settlement_vectors::{denominated, exhausted, funded_bid, held, pay};
use super::*;
use CivicActionV1 as Act;
use PetitionStepV1 as Step;
use guidance::{
    SaleV1, SettlementChangeV1::*, SettlementEventV1, SettlementKindV1, SettlementTermsV1,
    SettlementV1, mul_floor,
};

fn disclose(s: &mut CivicStateV1, who: u8, group: u8) {
    let row = AccreditationV1 {
        holder: OfficerV1 {
            account: actor(who),
            group: [group; 32],
        },
        subject: [who; 32],
        evidence: [who; 32],
        service_eligible: true,
        completed_services: 2,
        delegate: None,
        valid_through: 500,
    };
    s.apply(&actor(20), 10, Act::Accredit(row.clone())).unwrap();
    s.apply(&actor(who), 10, Act::Accept(row.clone())).unwrap();
    s.apply(&actor(21), 10, Act::Confirm(row)).unwrap();
}

fn petition(s: &mut CivicStateV1, evidence: Id) -> Id {
    let filing = FilingV1 {
        principal: actor(10),
        speaker: actor(11),
        borrower: actor(10),
        underwriter: actor(12),
        custodian: actor(13),
        attestor: actor(14),
        evidence,
    };
    let case = digest(&filing).unwrap();
    s.apply(
        &actor(10),
        11,
        Act::Petition(PetitionCommandV1 {
            case,
            step: Step::File(Box::new(filing)),
        }),
    )
    .unwrap();
    case
}

// The incumbent controls first instance. Only a disjoint appeal quorum can
// order the independent investigation, whose cost alone is payable on closure.
fn review_comparison(baseline: Id, proposal: Id, report: Id) {
    use MaterialKindV1::*;
    let (_, mut s) = civic_replay::setup();
    for i in 10..=15 {
        disclose(&mut s, i, if i == 12 { 22 } else { i });
    }
    let cost = s.policy().investigation_cost;
    s.apply(&actor(25), 10, Act::FundInvestigations(cost))
        .unwrap();
    let case = petition(&mut s, baseline);
    assert_eq!(s.petition_status(case).unwrap().refusal, Some(R::Conflict));
    let step = |step| Act::Petition(PetitionCommandV1 { case, step });
    assert_eq!(
        s.apply(&actor(22), 11, step(Step::Refuse(baseline))),
        Err(R::Conflict)
    );
    s.apply(&actor(10), 11, step(Step::Appeal(proposal)))
        .unwrap();
    let order = step(Step::OrderHearing(digest(&(case, proposal)).unwrap()));
    assert_eq!(s.apply(&actor(12), 11, order.clone()), Err(R::Unauthorized));
    for i in [23, 24] {
        s.apply(&actor(i), 11, order.clone()).unwrap();
    }
    let publish = |kind, content| step(Step::Publish(PublicationV1 { kind, content }));
    assert_eq!(
        s.apply(&actor(12), 12, publish(Investigation, report)),
        Err(R::Unauthorized)
    );
    for (author, kind, content) in [
        (10, Proposal, proposal),
        (15, Competing, digest(&(baseline, proposal)).unwrap()),
        (11, NoAction, baseline),
        (14, Investigation, report),
        (11, Translation(report), digest(&(report, 1_u8)).unwrap()),
    ] {
        s.apply(&actor(author), 12, publish(kind, content)).unwrap();
    }
    let root = s.petition_status(case).unwrap().record;
    s.apply(&actor(21), 13, step(Step::AttestAvailable(root)))
        .unwrap();
    let fee = s
        .apply(&actor(21), 13, step(Step::Close(root)))
        .unwrap()
        .transfer
        .unwrap();
    assert_eq!((fee.to, fee.amount), (actor(14), cost));
    assert_eq!(s.escrow_balance(), Ok(0));
    s.validate().unwrap();
}

#[test]
fn i01_competition_returns_savings_to_customers_without_construction() {
    case("I01", |g| {
        let boxes = amount(g, "monthly_boxes");
        let old = funded_bid(1, boxes, 100 * amount(g, "old_yen"));
        let new = funded_bid(2, boxes, 100 * amount(g, "new_yen"));
        let mut customer = held("yen", 60, old.held);
        let monthly = pay(&mut customer, 12, new.held);
        let saving = customer.totals.custody;
        let annual = mul_floor(pay(&mut customer, 6, saving), 12, 1).unwrap();
        exhausted(&mut customer);
        // Withdraw the alternative construction application before any
        // commitment. The incumbent cannot force a project on the applicant.
        let m = denominated("yen", 65);
        let mut ledger = Ledger::new(&m, &[]);
        let mut plan = one_draw(&m, 66, saving);
        plan.comparison = digest(&(boxes, old.price, new.price)).unwrap();
        ledger
            .step(plan.order, 6, 11, ActionV1::Apply(plan.clone()))
            .unwrap();
        assert_eq!(
            ledger.step(plan.order, 12, 12, ActionV1::Decline),
            Err(R::Unauthorized)
        );
        let closed = ledger.step(plan.order, 6, 13, ActionV1::Decline).unwrap();
        assert_eq!(closed.stage, StageV1::Closed);
        let builds = ledger.replay.book.live;
        assert_eq!(builds, amount(g, "new_builds"));
        assert_eq!((closed.totals.issued, closed.totals.released), (0, 0));
        review_comparison(
            digest(&(boxes, old.price)).unwrap(),
            digest(&(boxes, new.price)).unwrap(),
            digest(&(monthly, annual, builds)).unwrap(),
        );
        json!({"new_monthly_yen": monthly, "annual_savings_yen": annual, "new_builds": builds})
    });
}

// Every person appears in each seat once over the complete rotation. This
// computes exact marginal expectations, independently of the real bond draw.
fn expected_bank_seats(population: u64, bank: u64, seats: u64) -> u64 {
    assert!(bank <= population && seats <= population && population > 0);
    let mut bank_seats = 0;
    for start in 0..population {
        for seat in 0..seats {
            bank_seats += u64::from((start + seat) % population < bank);
        }
    }
    assert_eq!(bank_seats % population, 0);
    bank_seats / population
}

fn sponsored_places(pool: u64, bond: u64, available: u64) -> u64 {
    use crate::{
        beacon,
        kura::Kura,
        query::store::LiveQueryStore,
        state::{State, World},
    };
    use iroha_data_model::block::BlockHeader;

    let state = State::new_for_testing(
        World::default(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let mut m = denominated("xor", 67);
    m.root = *state.network_id.as_bytes();
    let terms = ParticipationTermsV1 {
        campaign: [8; 32],
        cutoff: 11,
        slot: 19,
        maturity: 100,
        withdrawal_delay: 2,
        registration_floor: bond,
        election_floor: bond,
        tenure: 2,
        required_services: 1,
        backing_terms: [9; 32],
        invitations: 4,
        alternates: 0,
        cohort_floor: 2,
        costs: ServiceCostsV1 {
            time: 1,
            relief: 1,
            access: 1,
            travel: 1,
            translation: 1,
        },
        advance: 1,
        seal_from: 21,
        service_end: 31,
        erase_from: 34,
        panel: PanelRuleV1::Binding,
    };
    let mut policy = civic_replay::setup().1.policy().clone();
    policy.escrow = m.custody();
    policy.experiment = Some(terms);
    m.civic_policy = Some(frame(&policy).unwrap());
    let mut s = CivicStateV1::new(policy).unwrap();
    for i in 10..=14 {
        disclose(&mut s, i, i);
    }
    let applicants: Vec<_> = (30..30 + u8::try_from(available).unwrap())
        .map(|i| {
            disclose(&mut s, i, i);
            s.apply(&actor(i), 10, Act::ApplyForBacking).unwrap();
            actor(i)
        })
        .collect();
    let sponsor = actor(10);
    let outcome = s.apply(&sponsor, 11, Act::Subscribe(pool)).unwrap();
    assert_eq!(
        s.apply(&sponsor, 11, Act::ApplyForBacking),
        Err(R::Conflict)
    );
    let mut book = Book::new(&m).unwrap();
    let cash = book.fund_administration(&m.manager).unwrap();
    account_cash(&mut book, &cash).unwrap();
    let op = OperationV1 {
        facility: m.facility,
        business: m.facility,
        prior: book.revision,
        operation: [101; 32],
        mandate: m.id().unwrap(),
        action: ActionV1::Civic(frame(&Act::Subscribe(pool)).unwrap()),
    };
    let applied = apply_entry(
        &mut book,
        &m,
        &sponsor,
        &op,
        None,
        11,
        journal::CivicStep {
            hearing_funding: false,
            had_service: false,
            outcome: Some(outcome),
        },
    )
    .unwrap();
    assert_eq!(applied.cash, vec![Cash::Lock(pool)]);
    assert_eq!(s.escrow_balance(), Ok(book.civic_balance));
    // The separate 120 XOR request has neither an investigation allocation
    // nor authority to draw on the subscription pool.
    let id = petition(&mut s, digest(&(m.currency.clone(), 120_u64)).unwrap());
    assert_eq!(s.petition_status(id).unwrap().refusal, Some(R::Capacity));
    assert_eq!(
        account_cash(&mut book, &[Cash::Pay(sponsor.clone(), 120)]),
        Err(R::Limit)
    );
    assert_eq!((book.totals.issued, book.civic_balance), (0, pool));
    assert_eq!(
        s.apply(&sponsor, terms.slot, Act::RecordDraw),
        Err(R::Pending)
    );

    let (key, pulse) = beacon::signed_persisted_pulse_fixture_for_world(
        state.network_id,
        terms.slot,
        &state.ivm_execution_budget(),
    );
    let header = BlockHeader::new(terms.slot.try_into().unwrap(), None, None, 0, 0);
    let mut block = state.block(header);
    block
        .world
        .install_global_beacon_fixture_for_testing(key, pulse, &beacon::pulse_context_fixture_v1())
        .unwrap();
    let tx = block.transaction();
    let mut replay = s.clone();
    let observed = s.sync_pulse(&tx).unwrap();
    replay
        .replay_pulse(&*tx.world, &state.network_id, terms.slot, &observed)
        .unwrap();
    assert_eq!(s, replay);
    s.apply(&sponsor, terms.slot, Act::RecordDraw).unwrap();
    s.validate().unwrap();
    assert!(!s.backed(&sponsor));
    let mut places = 0;
    for member in applicants {
        if let Some(entry) = s.proposed_registration(&member, terms.slot) {
            assert_eq!(entry.principal, bond);
            assert!(!s.eligible_for_service(&member, terms.slot));
            assert!(s.eligible_for_service(&member, terms.slot + terms.tenure));
            places += 1;
        }
    }
    places
}

#[test]
fn i12_availability_bias_and_pooled_citizenship_are_independent() {
    case("I12", |g| {
        let bank = amount(g, "bank_available");
        let seats = amount(g, "seats");
        let available = bank + amount(g, "others_available");
        let full = expected_bank_seats(amount(g, "citizens"), bank, seats);
        let restricted = expected_bank_seats(available, bank, seats);
        let places = sponsored_places(
            amount(g, "subscriptions_xor"),
            amount(g, "illustrative_bond_xor"),
            available,
        );
        json!({"expected_bank_full": full, "expected_bank_available": restricted,
               "sponsored_places": places})
    });
}

#[test]
fn i03_ferry_cost_preserves_the_whole_comparison_population() {
    case("I03", |g| {
        let count = amount(g, "boardings");
        let fares = amounts(g, "would_travel");
        let cohort: Vec<_> = (0..count).collect();
        let frozen = digest(&(cohort.clone(), fares.clone())).unwrap();
        let budget = amount(g, "paid_yen");
        let mut sponsor = held("yen", 61, budget);
        let unit = budget.checked_div(count).unwrap();
        let paid = cohort
            .iter()
            .map(|_| pay(&mut sponsor, 8, unit))
            .try_fold(0, add)
            .unwrap();
        exhausted(&mut sponsor);
        let mut additional = Vec::new();
        let mut costs = Vec::new();
        for &usual in &fares {
            // In this paired synthetic population the first 'usual' ticket
            // IDs would travel anyway. Never drop them from the expense base.
            assert!(usual <= count);
            let extra = u64::try_from(cohort.iter().filter(|&&id| id >= usual).count()).unwrap();
            additional.push(extra);
            costs.push(paid.checked_div(extra));
        }
        assert_eq!(digest(&(cohort, fares)).unwrap(), frozen);
        review_comparison(
            frozen,
            digest(&(count, budget)).unwrap(),
            digest(&(paid, additional.clone(), costs.clone())).unwrap(),
        );
        json!({"additional": additional, "per_boarding_yen": unit, "per_additional_yen": costs})
    });
}

// Three institutions attest the same mixed-denomination purchase. No loan is
// originated. Existing XOR can meet only the separately accepted local bill.
fn consent(quote: u64, gap: u64, units: u64) {
    let m = denominated("yen", 62);
    let mut book = SettlementV1::new(SettlementTermsV1 {
        mandate: m.id().unwrap(),
        order: [44; 32],
        claim: [45; 32],
        deadline: 50,
        reviewer: digest(&m.appeal).unwrap(),
        review_at: 75,
        currency: [60; 32],
        custodian: digest(&m.custodian).unwrap(),
        inspector: digest(&actor(9)).unwrap(),
        local: digest(&actor(8)).unwrap(),
        common: digest(&m.auditor).unwrap(),
        foreign: Some(digest(&actor(26)).unwrap()),
        residual_risk: guidance::SettlementRiskV1::Local,
        kind: SettlementKindV1::Import {
            invoice: quote,
            substitution: gap,
            local_due: units,
            local_currency: [61; 32],
        },
    })
    .unwrap();
    let consent = book.terms().consent().unwrap();
    let mut record = |id: u8, who, change| {
        let ActionV1::Settlement { action, .. } = outside(id, change) else {
            unreachable!()
        };
        book.apply(SettlementEventV1 {
            operation: [id + 10; 32],
            actor: digest(&actor(who)).unwrap(),
            height: 23,
            action,
        })
    };
    record(1, 3, consent).unwrap();
    let yen = pledge(70, 60, quote - gap);
    assert_eq!(record(2, 2, yen), Err(R::Pending));
    record(3, 8, consent).unwrap();
    assert_eq!(record(4, 2, yen), Err(R::Pending));
    record(8, 26, consent).unwrap();
    record(4, 2, yen).unwrap();
    assert_eq!(record(5, 2, Finalize), Err(R::Pending));
    record(6, 2, pledge(72, 61, units)).unwrap();
    record(7, 2, Finalize).unwrap();
    assert!(book.backed());
}

#[test]
fn i09_mandatory_repurchase_has_its_own_yen_provision() {
    case("I09", |g| {
        let quote = amount(g, "quote_yen");
        let units = amount(g, "accepted_xor");
        let mut yen = held("yen", 62, amount(g, "orders_yen"));
        account_cash(&mut yen, &[Cash::Lock(amount(g, "fund_yen"))]).unwrap();
        assert_eq!(
            account_cash(&mut yen, &[Cash::Pay(actor(8), quote)]),
            Err(R::Limit)
        );
        let available = yen.totals.custody;
        let gap = sub(quote, available).unwrap();
        let mut xor = held("xor", 63, units);
        consent(quote, gap, units);
        pay(&mut yen, 8, available);
        pay(&mut xor, 8, units);
        exhausted(&mut yen);
        exhausted(&mut xor);
        let mut needed = Vec::new();
        for required in g["buyback_required"].as_array().unwrap() {
            let mut provision = held("yen", 64, 0);
            if required.as_bool().unwrap() {
                let price = mul_floor(gap, 100, units).unwrap();
                let a = funded_bid(1, units, price);
                let b = funded_bid(2, units, price);
                // Both are funded alternatives for the same existing units.
                // No primary purchase can clear against the full invoice.
                let market = SaleV1 {
                    existing: units,
                    cap: units,
                    minimum: quote,
                    matched: 0,
                    match_required: 0,
                };
                let result = market.clear(23, &[a, b]).unwrap();
                assert_eq!(market.clear(23, &[b, a]), Ok(result.clone()));
                assert_eq!((result.issued, result.fills[&b.id].refund), (0, b.held));
                let payment = result.fills[&a.id].existing_paid;
                assert_eq!(
                    account_cash(&mut provision, &[Cash::Pay(actor(8), payment)]),
                    Err(R::Limit)
                );
                account_cash(&mut provision, &[Cash::Lock(payment)]).unwrap();
            }
            needed.push(provision.totals.custody);
        }
        json!({"gap_yen": gap, "additional_yen_needed": needed, "automatic_retirement_xor": (xor.totals.retired)})
    });
}
