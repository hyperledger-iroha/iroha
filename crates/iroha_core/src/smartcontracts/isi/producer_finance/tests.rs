//! Article 18 candidate transitions. All balances start in minor units.
//! These tests cannot supply a binding Parliament certificate.
use super::*;
use crate::{
    kura::Kura,
    query::store::LiveQueryStore,
    runtime::activate_additions_for_testing,
    state::{State, World},
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    block::{BlockHeader, consensus::SumeragiRootScope},
    governance::economics::guidance::ObservationV1,
};

fn actor(i: u8) -> AccountId {
    AccountId::new(
        KeyPair::from_seed(vec![i; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    )
}

fn order(m: &MandateV1) -> CommitmentV1 {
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

fn authorization(mandate: &MandateV1, action: EconomicActionV1) -> AuthorizationV1 {
    AuthorizationV1 {
        root: mandate.root,
        facility: mandate.facility,
        sequence: mandate.sequence,
        mandate: mandate.id().unwrap(),
        predecessor: mandate.predecessor,
        action,
        certificate: [13; 32],
        activated_at: 21,
    }
}

fn records(tx: &StateTransaction<'_, '_>) -> BTreeMap<String, Vec<u8>> {
    tx.world
        .economic_records
        .iter()
        .map(|(key, bytes)| (key.clone(), bytes.clone()))
        .collect()
}

#[test]
fn recording_a_grant_requires_selection_and_refusals_leave_no_writes() {
    let mandate = sample_mandate();
    let grant = authorization(&mandate, EconomicActionV1::Grant);
    let fund = ExecuteEconomicOperationV1::new(&OperationV1 {
        facility: mandate.facility,
        mandate: grant.mandate,
        business: mandate.facility,
        operation: [15; 32],
        prior: 1,
        action: ActionV1::FundAdministration,
    })
    .unwrap();
    for selected in [false, true] {
        let world = World::new();
        if selected {
            activate_additions_for_testing(&world, PARLIAMENT_ECONOMICS.module).unwrap();
        }
        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(BlockHeader::new(
            iroha_primitives::nonzero!(21_u64),
            None,
            None,
            1000,
            0,
        ));
        let mut tx = block.transaction();
        assert_eq!(installed(tx.world.runtime_selection()), selected);
        if !selected {
            assert_eq!(
                record_mandate(&mut tx.world, &grant, &mandate),
                Err(R::Closed)
            );
            assert!(fund.clone().execute(&mandate.manager, &mut tx).is_err());
            assert!(records(&tx).is_empty());
            continue;
        }
        let malformed = AuthorizationV1 {
            certificate: [0; 32],
            ..grant
        };
        assert_eq!(
            record_mandate(&mut tx.world, &malformed, &mandate),
            Err(R::Unauthorized)
        );
        assert_eq!(head(&*tx.world, mandate.facility), Ok(None));
        assert!(records(&tx).is_empty());

        record_mandate(&mut tx.world, &grant, &mandate).unwrap();
        let current = Some((mandate.sequence, grant.mandate));
        assert_eq!(head(&*tx.world, mandate.facility), Ok(current));
        let committed = records(&tx);
        assert_eq!(committed.len(), 3);
        assert_eq!(
            load_book(&*tx.world, mandate.facility)
                .unwrap()
                .unwrap()
                .revision,
            1
        );
        let id = hex::encode(grant.mandate);
        assert_eq!(
            committed[&format!("mandate/{id}")],
            frame(&mandate).unwrap()
        );
        assert_eq!(
            committed[&format!("authorization/{id}")],
            frame(&grant).unwrap()
        );
        assert_eq!(
            record_mandate(&mut tx.world, &grant, &mandate),
            Err(R::Stale)
        );
        assert_eq!(records(&tx), committed);

        let mut stale = mandate.clone();
        stale.sequence += 1;
        stale.predecessor = Some([99; 32]);
        let mut amendment = authorization(&stale, EconomicActionV1::Amend);
        amendment.certificate = [14; 32];
        assert_eq!(
            record_mandate(&mut tx.world, &amendment, &stale),
            Err(R::Stale)
        );
        assert_eq!(records(&tx), committed);

        let proposal = crate::governance::economic_authority::tests::example();
        let mismatch = OperationV1 {
            facility: mandate.facility,
            mandate: [42; 32],
            business: mandate.facility,
            operation: [16; 32],
            prior: 1,
            action: ActionV1::CreateEconomicAttempt {
                proposal: frame(&proposal).unwrap(),
                attempt_sequence: 0,
            },
        };
        assert_eq!(
            super::super::parliament_anonymous::create_economic_attempt(
                &mismatch,
                &mandate.manager,
                &mut tx,
            ),
            Err(Error::InvariantViolation(
                "economic proposal does not match the signed operation".into()
            ))
        );
        assert!(tx.world.parliament_anonymous_attempts.is_empty());
        assert_eq!(records(&tx), committed);

        let mut invalid = fund.clone();
        invalid.payload.push(0);
        assert_eq!(invalid.operation(), Err(R::InvalidTerms));
        for instruction in [invalid, fund.clone()] {
            assert!(instruction.execute(&mandate.manager, &mut tx).is_err());
            assert!(!tx.is_execution_deferred());
            assert_eq!(head(&*tx.world, mandate.facility), Ok(current));
            assert_eq!(records(&tx), committed);
            assert!(tx.world.assets.is_empty());
        }
        // Keep the active binding but remove its backing storage from the selection.
        tx.world.runtime_selection.get_mut().installed_storage =
            crate::runtime::founded_selection()
                .unwrap()
                .installed_storage;
        assert!(!installed(tx.world.runtime_selection()));
        assert!(fund.clone().execute(&mandate.manager, &mut tx).is_err());
        assert_eq!(records(&tx), committed);
    }
}

#[test]
fn subscribed_funding_refuses_issuance_guidance() {
    let mandate = sample_mandate();
    let mut book = Book::new(&mandate).unwrap();
    let before = book.clone();
    let report = ObservationV1 {
        publisher: digest(&mandate.publisher).unwrap(),
        units: [2; 32],
        evidence: [3; 32],
        quarter: 1,
        version: 1,
        available_at: 110,
        expires_at: 120,
        disputed: false,
        cash_basket: 100,
        trailing: 1000,
        living_bp: 400,
        average_bp: 200,
        loss_bp: 1000,
        gap_bp: -200,
        depth: 1,
        realizable: 100,
        required: 100,
    };
    assert_eq!(book.observe(report, 110), Err(R::Unauthorized));
    assert_eq!(book, before);
}

#[test]
fn facility_and_order_frames_are_distinct() {
    let mandate = sample_mandate();
    let book = Book::new(&mandate).unwrap();
    let loan = Loan::open(order(&mandate), &mandate, &actor(6), 10).unwrap();
    let book_bytes = frame(&book).unwrap();
    let loan_bytes = frame(&loan).unwrap();
    assert_eq!(read_frame::<Book>(&book_bytes).unwrap(), book);
    assert_eq!(read_frame::<Loan>(&loan_bytes).unwrap(), loan);
    assert!(read_frame::<Book>(&loan_bytes).is_err());
    assert!(read_frame::<Loan>(&book_bytes).is_err());
}

#[test]
fn suspension_preserves_reserved_exposure() {
    let mut mandate = sample_mandate();
    let mut book = Book::new(&mandate).unwrap();
    book.reserve(&mandate, &order(&mandate), 200, 20).unwrap();
    let totals = book.totals;
    mandate.predecessor = Some(mandate.id().unwrap());
    mandate.sequence += 1;
    let auth = authorization(&mandate, EconomicActionV1::Suspend);
    auth.validate(&mandate).unwrap();
    book.successor(&auth, &mandate).unwrap();
    assert_eq!(book.terms, mandate);
    assert_eq!(book.totals, totals);
    assert!(!book.admits(21));
}

#[test]
fn missing_schedule_refuses_funding_before_moving_cash() {
    let mandate = sample_mandate();
    let mut book = Book::new(&mandate).unwrap();
    let producer = actor(6);
    let mut loan = Loan::open(order(&mandate), &mandate, &producer, 10).unwrap();
    loan.stage = StageV1::Reserved;
    loan.c.schedule.clear();
    let mut cash = Vec::new();
    for (signer, action) in [
        (&producer, ActionV1::Deposit),
        (&mandate.manager, ActionV1::Start),
    ] {
        let op = OperationV1 {
            facility: mandate.facility,
            mandate: loan.c.mandate,
            business: loan.c.order,
            operation: [12; 32],
            prior: loan.revision,
            action,
        };
        assert_eq!(
            loan.step(&mut book, &mandate, signer, &op, 20, &mut cash),
            Err(R::Evidence)
        );
        assert!(cash.is_empty());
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

#[test]
fn quote_and_claim_windows_include_their_endpoints() {
    let mut m = sample_mandate();
    m.review = 80;
    m.expires = 80;
    let mut c = order(&m);
    c.quote_until = m.starts - 1;
    assert_eq!(c.validate(&m), Err(RefusalV1::InvalidTerms));
    c.quote_until = m.starts;
    c.schedule[0].deadline = c.schedule[0].earliest;
    assert_eq!(c.validate(&m), Ok(()));
    c.schedule[0].deadline -= 1;
    assert_eq!(c.validate(&m), Err(RefusalV1::InvalidTerms));
    c.schedule[0].deadline += 1;

    for (title, due, last) in [(75, 90, 75), (90, 75, 75), (90, 90, 80)] {
        c.title_until = title;
        c.due = due;
        c.schedule[1].deadline = last;
        assert_eq!(c.validate(&m), Ok(()));
        c.schedule[1].deadline += 1;
        assert_eq!(c.validate(&m), Err(RefusalV1::InvalidTerms));
    }
}

#[test]
fn i18_only_the_selected_provider_can_fund_the_approved_order() {
    let m = sample_mandate();
    let c = order(&m);
    assert_eq!(
        Loan::open(c.clone(), &m, &c.buyer, m.starts),
        Err(RefusalV1::Unauthorized)
    );
    let mut loan = Loan::open(c.clone(), &m, &c.producer, m.starts).unwrap();
    let mut book = Book::new(&m).unwrap();
    let mut request = 0_u8;
    let mut step = |loan: &mut Loan, signer: &AccountId, height, action| {
        request += 1;
        let op = OperationV1 {
            facility: m.facility,
            mandate: c.mandate,
            business: c.order,
            operation: [request; 32],
            prior: loan.revision,
            action,
        };
        let mut cash = Vec::new();
        let result = loan.step(&mut book, &m, signer, &op, height, &mut cash);
        assert!(result.is_ok() || cash.is_empty());
        result.map(|()| cash)
    };

    let chosen = &c.service_provider;
    let other = actor(12);
    let quote = QuoteV1 {
        application: digest(&c).unwrap(),
        group: [20; 32],
        dealer: c.dealer,
        protection: 200,
        fee: 40,
        valid_until: 30,
        rights: c.rights,
        evidence: [21; 32],
        fx: None,
    };
    let alternative = QuoteV1 {
        group: [22; 32],
        evidence: [23; 32],
        protection: 100,
        fee: 20,
        ..quote
    };
    assert_eq!(
        step(&mut loan, chosen, 14, ActionV1::Quote(quote)),
        Ok(vec![])
    );
    assert_eq!(
        step(&mut loan, &other, 15, ActionV1::Quote(alternative)),
        Ok(vec![])
    );
    assert_eq!(
        step(&mut loan, &c.producer, 16, ActionV1::Choose(chosen.clone())),
        Ok(vec![])
    );
    assert_eq!(
        step(&mut loan, chosen, 17, ActionV1::Subscribe),
        Err(RefusalV1::Pending)
    );
    let selection = loan.selection().unwrap();
    for signer in [
        &c.buyer,
        &c.supplier,
        &c.inspector,
        &m.auditor,
        &m.custodian,
    ] {
        let approval = ActionV1::Approve {
            selection,
            evidence: digest(signer).unwrap(),
        };
        assert_eq!(step(&mut loan, signer, 18, approval), Ok(vec![]));
    }
    assert_eq!(
        step(&mut loan, &other, 19, ActionV1::Subscribe),
        Err(RefusalV1::Unauthorized)
    );
    assert_eq!(
        step(&mut loan, chosen, 19, ActionV1::Subscribe),
        Ok(vec![Cash::Lock(1_000)])
    );
    assert_eq!(
        step(&mut loan, &m.manager, 20, ActionV1::Reserve),
        Ok(vec![])
    );
    assert_eq!(loan.stage, StageV1::Reserved);
    assert_eq!((loan.undrawn, loan.protection), (800, 200));
    assert_eq!((book.totals.undrawn, book.totals.at_risk), (800, 600));
    assert_eq!((book.totals.issued, book.totals.reserved_issue), (0, 0));
    assert_eq!(read_frame::<Loan>(&frame(&loan).unwrap()), Ok(loan));
    assert_eq!(read_frame::<Book>(&frame(&book).unwrap()), Ok(book));
}

#[test]
fn projection_binds_the_facility_and_checks_the_signer_before_publication() {
    let m = sample_mandate();
    let book = Book::new(&m).unwrap();
    let c = order(&m);
    let mut op = OperationV1 {
        facility: m.facility,
        mandate: m.id().unwrap(),
        business: c.order,
        operation: [19; 32],
        prior: 0,
        action: ActionV1::Apply(c.clone()),
    };
    assert_eq!(
        project(book.clone(), None, &c.producer, &op, m.starts),
        Ok(())
    );
    assert_eq!(
        project(book.clone(), None, &c.buyer, &op, m.starts),
        Err(R::Unauthorized)
    );
    op.facility = [42; 32];
    assert_eq!(
        project(book, None, &c.producer, &op, m.starts),
        Err(R::Stale)
    );
    assert_eq!(add(u64::MAX, 1), Err(R::Overflow));
    assert_eq!(sub(0, 1), Err(R::Overflow));
}

#[test]
fn installing_the_table_alone_grants_no_economic_authority() {
    let world = World::default();
    assert!(!installed(world.view().runtime_selection()));
    activate_additions_for_testing(&world, PARLIAMENT_ECONOMICS.module).unwrap();
    assert!(installed(world.view().runtime_selection()));
    activate_additions_for_testing(
        &world,
        runtime::catalog::additions::PARLIAMENT_ANONYMOUS.module,
    )
    .unwrap();
    assert!(installed(world.view().runtime_selection()));
    activate_additions_for_testing(&world, PARLIAMENT_ECONOMICS.module).unwrap();
    let mut incomplete = world.view().runtime_selection().clone();
    incomplete.installed_storage.clear();
    assert!(!installed(&incomplete));
    let mut block = world.block();
    block
        .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
            SumeragiRootScope::Global,
        ))
        .unwrap();
    block.commit();
    let state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let mut block = state.block(BlockHeader::new(
        iroha_primitives::nonzero!(1_u64),
        None,
        None,
        1,
        0,
    ));
    let mut tx = block.transaction();
    let m = sample_mandate();
    let auth = AuthorizationV1 {
        activated_at: 1,
        ..authorization(&m, EconomicActionV1::Grant)
    };
    assert_eq!(auth.validate(&m), Ok(()));
    assert_eq!(enact(&mut tx.world, &auth, &m), Err(R::Unauthorized));
    let op = OperationV1 {
        facility: m.facility,
        mandate: auth.mandate,
        business: m.facility,
        operation: [19; 32],
        prior: 0,
        action: ActionV1::FundAdministration,
    };
    for action in [
        ActionV1::FundAdministration,
        ActionV1::CreateEconomicAttempt {
            proposal: frame(&crate::governance::economic_authority::tests::example()).unwrap(),
            attempt_sequence: 1,
        },
    ] {
        let request = OperationV1 {
            action,
            ..op.clone()
        };
        assert_eq!(
            ExecuteEconomicOperationV1::new(&request)
                .unwrap()
                .execute(&m.manager, &mut tx),
            Err(refused(R::Unauthorized))
        );
    }
    assert!(tx.world.economic_records.is_empty());
    assert!(tx.world.parliament_anonymous_attempts.is_empty());
    assert_eq!(head(&*tx.world, m.facility), Ok(None));

    let mut book = Book::new(&m).unwrap();
    book.revision = 9;
    let key = book_key(m.facility);
    tx.world
        .economic_records
        .insert(key.clone(), frame(&book).unwrap());
    assert_eq!(
        head(&*tx.world, m.facility),
        Ok(Some((m.sequence, auth.mandate)))
    );
    tx.world.economic_records.insert(key, vec![0]);
    assert!(head(&*tx.world, m.facility).is_err());
}
