//! Article 18 candidate transitions. All balances start in minor units.
//! These tests cannot supply a binding Parliament certificate.
use super::*;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::governance::economics::guidance::ObservationV1;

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
    for (room, expected) in [(599, Err(R::Limit)), (600, Ok(()))] {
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
    assert_eq!(c.validate(&m), Err(R::Duplicate));
    c.schedule.clear();
    assert_eq!(c.validate(&m), Err(R::InvalidTerms));
}

#[test]
fn quote_and_claim_windows_include_their_endpoints() {
    let mut m = sample_mandate();
    m.review = 80;
    m.expires = 80;
    let mut c = order(&m);
    c.quote_until = m.starts - 1;
    assert_eq!(c.validate(&m), Err(R::InvalidTerms));
    c.quote_until = m.starts;
    c.schedule[0].deadline = c.schedule[0].earliest;
    assert_eq!(c.validate(&m), Ok(()));
    c.schedule[0].deadline -= 1;
    assert_eq!(c.validate(&m), Err(R::InvalidTerms));
    c.schedule[0].deadline += 1;

    for (title, due, last) in [(75, 90, 75), (90, 75, 75), (90, 90, 80)] {
        c.title_until = title;
        c.due = due;
        c.schedule[1].deadline = last;
        assert_eq!(c.validate(&m), Ok(()));
        c.schedule[1].deadline += 1;
        assert_eq!(c.validate(&m), Err(R::InvalidTerms));
    }
}

fn funding_step(
    book: &mut Book,
    m: &MandateV1,
    loan: &mut Loan,
    signer: &AccountId,
    height: u64,
    action: ActionV1,
) -> Result<Vec<Cash>> {
    let op = OperationV1 {
        facility: m.facility,
        mandate: loan.c.mandate,
        business: loan.c.order,
        operation: [u8::try_from(loan.revision + 1).unwrap(); 32],
        prior: loan.revision,
        action,
    };
    let mut cash = Vec::new();
    let result = loan.step(book, m, signer, &op, height, &mut cash);
    assert!(result.is_ok() || cash.is_empty());
    result?;
    loan.revision += 1;
    Ok(cash)
}

fn quoted_order(
    m: &MandateV1,
    c: &CommitmentV1,
    valid_until: u64,
    protection: u64,
    fee: u64,
) -> Loan {
    assert_eq!(
        Loan::open(c.clone(), m, &c.buyer, m.starts),
        Err(R::Unauthorized)
    );
    let mut loan = Loan::open(c.clone(), m, &c.producer, m.starts).unwrap();
    let mut book = Book::new(m).unwrap();
    let mut step = |loan: &mut Loan, signer: &AccountId, height, action| {
        funding_step(&mut book, m, loan, signer, height, action)
    };
    let chosen = &c.service_provider;
    let other = actor(12);
    let quote = QuoteV1 {
        application: digest(c).unwrap(),
        group: [20; 32],
        dealer: c.dealer,
        protection,
        fee,
        valid_until,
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
    loan
}

fn approve_quotes(m: &MandateV1, mut loan: Loan) -> Loan {
    let c = loan.c.clone();
    let chosen = &c.service_provider;
    let mut book = Book::new(m).unwrap();
    let mut step = |loan: &mut Loan, signer: &AccountId, height, action| {
        funding_step(&mut book, m, loan, signer, height, action)
    };
    assert_eq!(
        step(&mut loan, &c.producer, 16, ActionV1::Choose(chosen.clone())),
        Ok(vec![])
    );
    assert_eq!(
        step(&mut loan, chosen, 17, ActionV1::Subscribe),
        Err(R::Pending)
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
    loan
}

fn approved_order(m: &MandateV1, valid_until: u64) -> Loan {
    approve_quotes(m, quoted_order(m, &order(m), valid_until, 200, 40))
}

#[test]
fn selection_closes_with_reservation_even_when_the_quote_remains_firm() {
    let m = sample_mandate();
    let c = order(&m);
    let mut loan = quoted_order(&m, &c, c.title_until, 200, 40);
    let mut book = Book::new(&m).unwrap();
    let choose = ActionV1::Choose(c.service_provider.clone());
    let before = loan.clone();
    assert_eq!(
        funding_step(&mut book, &m, &mut loan, &c.producer, 31, choose.clone()),
        Err(R::Expired)
    );
    assert_eq!(loan, before);
    assert_eq!(
        funding_step(&mut book, &m, &mut loan, &c.producer, 30, choose),
        Ok(vec![])
    );
}

#[test]
fn i18_only_the_selected_provider_can_fund_the_approved_order() {
    let m = sample_mandate();
    let mut loan = approved_order(&m, 30);
    let mut book = Book::new(&m).unwrap();
    let chosen = loan.c.service_provider.clone();
    assert_eq!(
        funding_step(
            &mut book,
            &m,
            &mut loan,
            &actor(12),
            19,
            ActionV1::Subscribe
        ),
        Err(R::Unauthorized)
    );
    assert_eq!(
        funding_step(&mut book, &m, &mut loan, &chosen, 19, ActionV1::Subscribe),
        Ok(vec![Cash::Lock(1_000)])
    );
    assert_eq!(
        funding_step(&mut book, &m, &mut loan, &m.manager, 20, ActionV1::Reserve),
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
fn subscription_and_reservation_share_the_last_height_and_refund_afterwards() {
    use ActionV1::{Expire, Reserve, Subscribe};
    for (review, quote, last, late) in [
        (450, u64::MAX, 30, R::Expired), // first claim
        (450, 24, 24, R::Expired),       // selected quote
        (23, u64::MAX, 23, R::Closed),   // mandate review
    ] {
        let mut m = sample_mandate();
        m.review = review;
        let mut loan = approved_order(&m, quote);
        let provider = loan.c.service_provider.clone();
        let mut book = Book::new(&m).unwrap();
        let mut step = |loan: &mut Loan, signer: &AccountId, height, action| {
            funding_step(&mut book, &m, loan, signer, height, action)
        };
        let original = loan.clone();
        assert_eq!(step(&mut loan, &provider, last + 1, Subscribe), Err(late));
        assert_eq!(loan, original);
        assert_eq!(
            step(&mut loan, &provider, last, Subscribe),
            Ok(vec![Cash::Lock(1_000)])
        );
        let funded = loan.clone();
        assert_eq!(step(&mut loan, &provider, last, Expire), Err(R::Pending));
        assert_eq!(step(&mut loan, &m.manager, last + 1, Reserve), Err(late));
        assert_eq!(loan, funded);
        let refund = Cash::Pay(provider.clone(), 1_000);
        assert_eq!(
            step(&mut loan, &provider, last + 1, Expire),
            Ok(vec![refund])
        );
        assert_eq!((loan.stage, loan.protection), (StageV1::Closed, 0));
        assert_eq!(step(&mut loan, &provider, last + 1, Expire), Err(R::Closed));

        let mut on_time = funded;
        assert_eq!(step(&mut on_time, &m.manager, last, Reserve), Ok(vec![]));
        assert_eq!(on_time.stage, StageV1::Reserved);
    }
}

#[test]
fn pre_reservation_expiry_requires_the_schedule_and_any_selected_offer() {
    use ActionV1::{Expire, Reserve, Subscribe};
    let m = sample_mandate();
    let mut book = Book::new(&m).unwrap();
    let mut loan = Loan::open(order(&m), &m, &actor(6), 10).unwrap();
    let provider = loan.c.service_provider.clone();
    let mut step = |loan: &mut Loan, signer: &AccountId, height, action| {
        funding_step(&mut book, &m, loan, signer, height, action)
    };
    let mut selected = loan.clone();
    selected.stage = StageV1::Selected;
    assert_eq!(step(&mut selected, &provider, 31, Expire), Err(R::Evidence));
    assert_eq!(step(&mut loan, &provider, 30, Expire), Err(R::Pending));
    assert_eq!(step(&mut loan, &provider, 31, Expire), Ok(vec![]));

    let mut approved = approved_order(&m, 60);
    let mut funded = approved.clone();
    step(&mut funded, &provider, 19, Subscribe).unwrap();
    approved.c.schedule.clear();
    funded.c.schedule.clear();
    assert_eq!(
        step(&mut approved, &provider, 20, Subscribe),
        Err(R::Evidence)
    );
    assert_eq!(step(&mut funded, &m.manager, 20, Reserve), Err(R::Evidence));
    assert_eq!(step(&mut funded, &provider, 81, Expire), Err(R::Evidence));
}

#[test]
fn unreserved_funds_can_be_returned_on_suspension_or_termination() {
    let m = sample_mandate();
    for action in [EconomicActionV1::Suspend, EconomicActionV1::Terminate] {
        let mut book = Book::new(&m).unwrap();
        let mut loan = approved_order(&m, 60);
        let provider = loan.c.service_provider.clone();
        funding_step(&mut book, &m, &mut loan, &provider, 19, ActionV1::Subscribe).unwrap();
        let mut next = m.clone();
        next.predecessor = Some(m.id().unwrap());
        next.sequence += 1;
        book.successor(&authorization(&next, action), &next)
            .unwrap();
        assert_eq!(
            funding_step(&mut book, &m, &mut loan, &m.manager, 21, ActionV1::Reserve),
            Err(R::Closed)
        );
        assert_eq!(
            funding_step(&mut book, &m, &mut loan, &provider, 21, ActionV1::Expire),
            Ok(vec![Cash::Pay(provider, 1_000)])
        );
    }
}

#[test]
fn subscribed_release_needs_approvals_inspection_and_final_funds() {
    let m = sample_mandate();
    let c = order(&m);
    let provider = &c.providers[0];
    let claim = c.schedule[0];
    let mut book = Book::new(&m).unwrap();
    let mut loan = Loan::open(c.clone(), &m, &c.producer, 12).unwrap();
    let mut cash = Vec::new();
    let mut step = |book: &mut Book, loan: &mut Loan, signer: &AccountId, height, action| {
        let op = OperationV1 {
            facility: m.facility,
            mandate: c.mandate,
            business: c.order,
            operation: [u8::try_from(loan.revision + 1).unwrap(); 32],
            prior: loan.revision,
            action,
        };
        loan.step(book, &m, signer, &op, height, &mut cash)?;
        loan.revision += 1;
        Ok::<_, R>(())
    };
    let quote = QuoteV1 {
        application: digest(&c).unwrap(),
        group: [113; 32],
        dealer: c.dealer,
        protection: 200,
        fee: 10,
        valid_until: 24,
        rights: c.rights,
        evidence: [114; 32],
        fx: None,
    };
    step(&mut book, &mut loan, provider, 13, ActionV1::Quote(quote)).unwrap();
    step(
        &mut book,
        &mut loan,
        &c.providers[1],
        14,
        ActionV1::Refuse([115; 32]),
    )
    .unwrap();
    step(
        &mut book,
        &mut loan,
        &c.producer,
        16,
        ActionV1::Choose(provider.clone()),
    )
    .unwrap();
    assert_eq!(
        step(&mut book, &mut loan, provider, 17, ActionV1::Subscribe),
        Err(R::Pending)
    );
    let selection = loan.selection().unwrap();
    for signer in [
        &c.buyer,
        &c.supplier,
        &c.inspector,
        &m.auditor,
        &m.custodian,
    ] {
        step(
            &mut book,
            &mut loan,
            signer,
            18,
            ActionV1::Approve {
                selection,
                evidence: digest(signer).unwrap(),
            },
        )
        .unwrap();
    }
    step(&mut book, &mut loan, provider, 19, ActionV1::Subscribe).unwrap();
    step(&mut book, &mut loan, &m.manager, 20, ActionV1::Reserve).unwrap();
    step(&mut book, &mut loan, &c.producer, 21, ActionV1::Deposit).unwrap();
    step(&mut book, &mut loan, &c.buyer, 22, ActionV1::Deposit).unwrap();
    step(&mut book, &mut loan, &m.manager, 23, ActionV1::Start).unwrap();
    assert_eq!(
        step(
            &mut book,
            &mut loan,
            &m.manager,
            30,
            ActionV1::Release(claim.id)
        ),
        Err(R::Evidence)
    );
    step(
        &mut book,
        &mut loan,
        &c.inspector,
        30,
        ActionV1::Inspect(ReleaseV1 {
            claim: claim.id,
            condition: claim.condition,
            inspection: [116; 32],
            accepted: true,
        }),
    )
    .unwrap();
    for status in [FinalityV1::Pending, FinalityV1::Covered] {
        step(
            &mut book,
            &mut loan,
            &m.custodian,
            31,
            ActionV1::Reconcile {
                claim: claim.id,
                status,
                evidence: [117; 32],
            },
        )
        .unwrap();
        if status == FinalityV1::Pending {
            assert_eq!(
                step(
                    &mut book,
                    &mut loan,
                    &m.manager,
                    32,
                    ActionV1::Release(claim.id)
                ),
                Err(R::Evidence)
            );
        }
    }
    // Neither the original signer nor its separately granted successor
    // can revive a release extinguished between inspection and payment.
    let mut transferred = book.clone();
    let mut retained = loan.clone();
    for action in [EconomicActionV1::Terminate, EconomicActionV1::Transfer] {
        let mut next = transferred.terms.clone();
        next.predecessor = Some(next.id().unwrap());
        next.sequence += 1;
        if action == EconomicActionV1::Transfer {
            next.manager = actor(15);
        }
        let auth = AuthorizationV1 {
            root: next.root,
            facility: next.facility,
            sequence: next.sequence,
            predecessor: next.predecessor,
            mandate: next.id().unwrap(),
            action,
            certificate: digest(&next).unwrap(),
            activated_at: 32,
        };
        auth.validate(&next).unwrap();
        transferred.successor(&auth, &next).unwrap();
        assert!(transferred.withdrawn(&m));
    }
    assert!(transferred.admits(33));
    let successor = transferred.terms.manager.clone();
    assert_eq!(
        step(
            &mut transferred,
            &mut retained,
            &m.manager,
            33,
            ActionV1::Release(claim.id)
        ),
        Err(R::Closed)
    );
    assert_eq!(
        step(
            &mut transferred,
            &mut retained,
            &successor,
            33,
            ActionV1::Release(claim.id)
        ),
        Err(R::Unauthorized)
    );
    let mut refunds = Vec::new();
    let expiry = OperationV1 {
        facility: m.facility,
        mandate: c.mandate,
        business: c.order,
        operation: [118; 32],
        prior: retained.revision,
        action: ActionV1::Expire,
    };
    retained
        .step(&mut transferred, &m, &c.producer, &expiry, 33, &mut refunds)
        .unwrap();
    assert_eq!(retained.stage, StageV1::Closed);
    assert_eq!(
        refunds,
        vec![
            Cash::Pay(provider.clone(), 800),
            Cash::Pay(provider.clone(), 200)
        ]
    );
    assert_eq!(
        (transferred.totals.undrawn, transferred.totals.at_risk),
        (0, 0)
    );
    step(
        &mut book,
        &mut loan,
        &m.manager,
        33,
        ActionV1::Release(claim.id),
    )
    .unwrap();
    assert_eq!(
        step(
            &mut book,
            &mut loan,
            &m.manager,
            34,
            ActionV1::Release(claim.id)
        ),
        Err(R::Duplicate)
    );
    // Compare ordinary repayment with an impaired order at the same cut.
    let mut workout_book = book.clone();
    let mut workout_loan = loan.clone();
    exercise_recovery(&mut workout_book, &mut workout_loan, &m, 0);
    let mut covered_book = book.clone();
    let mut covered_loan = loan.clone();
    exercise_recovery(&mut covered_book, &mut covered_loan, &m, 300);
    step(&mut book, &mut loan, &c.producer, 35, ActionV1::Repay(500)).unwrap();
    step(&mut book, &mut loan, &c.producer, 81, ActionV1::Expire).unwrap();
    assert_eq!(loan.stage, StageV1::Closed);
    assert_eq!(book.totals.returned, 500);
    assert_eq!(
        (
            book.totals.issued,
            book.totals.retired,
            book.totals.at_risk,
            book.totals.undrawn
        ),
        (0, 0, 0, 0)
    );
    assert_eq!(
        cash,
        vec![
            Cash::Lock(1000),
            Cash::Lock(200),
            Cash::Lock(200),
            Cash::Pay(c.supplier.clone(), 400),
            Cash::Pay(c.supplier.clone(), 500),
            Cash::Lock(500),
            Cash::Pay(provider.clone(), 500),
            Cash::Pay(provider.clone(), 300),
            Cash::Pay(provider.clone(), 200),
        ]
    );
    assert_eq!(read_frame::<Loan>(&frame(&loan).unwrap()).unwrap(), loan);
    assert_eq!(read_frame::<Book>(&frame(&book).unwrap()).unwrap(), book);
}

#[test]
fn civic_and_administration_cash_remain_reserved_together() {
    let m = sample_mandate();
    let mut book = Book::new(&m).unwrap();
    book.administrator = Some(m.manager.clone());
    book.totals.administration = m.limits.administration;
    book.civic_balance = 1;
    book.totals.custody = m.limits.administration;
    assert_eq!(book.validate(), Err(R::Limit));
    book.totals.custody += 1;
    assert_eq!(book.validate(), Ok(()));
    book.civic_balance = u64::MAX;
    assert_eq!(book.validate(), Err(R::Overflow));
}

fn exercise_recovery(book: &mut Book, loan: &mut Loan, m: &MandateV1, paid: u64) {
    use iroha_data_model::governance::economics::RecoveryV1;
    let producer = loan.c.producer.clone();
    let mut cash = Vec::new();
    let mut advance = |loan: &mut Loan, signer: &AccountId, height, action| {
        let op = OperationV1 {
            facility: m.facility,
            mandate: loan.c.mandate,
            business: loan.c.order,
            operation: [u8::try_from(loan.revision + 1).unwrap(); 32],
            prior: loan.revision,
            action,
        };
        loan.step(book, m, signer, &op, height, &mut cash)?;
        loan.revision += 1;
        Ok::<_, R>(op.operation)
    };
    if paid != 0 {
        advance(loan, &producer, 35, ActionV1::Repay(paid)).unwrap();
    }
    advance(loan, &producer, 81, ActionV1::Expire).unwrap();
    advance(loan, &m.manager, 151, ActionV1::Workout([77; 32])).unwrap();
    let loss = advance(
        loan,
        &m.auditor,
        152,
        ActionV1::WriteOff(RecoveryV1 {
            valuation: [78; 32],
            outstanding: 500 - paid,
            protected: 200,
        }),
    )
    .unwrap();
    if paid == 0 {
        assert_eq!(loan.stage, StageV1::Impaired);
        assert_eq!(
            advance(
                loan,
                &producer,
                153,
                ActionV1::Recover {
                    loss: [0; 32],
                    amount: 300
                }
            ),
            Err(R::Limit)
        );
        advance(
            loan,
            &producer,
            154,
            ActionV1::Recover { loss, amount: 299 },
        )
        .unwrap();
        assert_eq!(loan.stage, StageV1::Impaired);
        advance(loan, &producer, 155, ActionV1::Recover { loss, amount: 1 }).unwrap();
    }
    assert_eq!(loan.stage, StageV1::Closed);
    assert_eq!(
        advance(loan, &producer, 156, ActionV1::Recover { loss, amount: 1 }),
        Err(R::Closed)
    );
    assert_eq!(
        advance(loan, &producer, 157, ActionV1::PayFee),
        Err(R::Closed)
    );
    assert_eq!((loan.lost, loan.recovered), (300 - paid, 300 - paid));
    assert_eq!(
        (book.totals.realized, book.totals.recovered),
        (300 - paid, 300 - paid)
    );
    assert_eq!((book.totals.fees, book.totals.returned), (0, 500));
    let restored: Loan = read_frame(&frame(loan).unwrap()).unwrap();
    restored.validate(m).unwrap();
    assert_eq!(&restored, loan);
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
fn amendment_preserves_the_manager_of_a_live_commitment() {
    let mandate = sample_mandate();
    let mut book = Book::new(&mandate).unwrap();
    let commitment = order(&mandate);
    book.reserve(&mandate, &commitment, 200, 20).unwrap();
    let original = book.clone();
    assert_eq!(original.totals.undrawn, commitment.principal);

    let mut next = mandate.clone();
    next.predecessor = Some(mandate.id().unwrap());
    next.sequence += 1;
    next.manager = actor(15);
    let amendment = authorization(&next, EconomicActionV1::Amend);
    amendment.validate(&next).unwrap();
    assert_eq!(book.successor(&amendment, &next), Err(R::Unauthorized));
    assert_eq!(book, original);

    next.manager = mandate.manager.clone();
    next.annex = [91; 32];
    let amendment = authorization(&next, EconomicActionV1::Amend);
    amendment.validate(&next).unwrap();
    book.successor(&amendment, &next).unwrap();
    assert_eq!(book.terms, next);
    assert_eq!(book.totals, original.totals);
    assert!(!book.withdrawn(&mandate));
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
fn projection_binds_the_facility_and_checks_the_signer_before_publication() {
    use crate::{
        kura::Kura,
        query::store::LiveQueryStore,
        state::{State, World},
    };
    use iroha_data_model::block::BlockHeader;

    let state = State::new_for_testing(
        World::new(),
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let mut block = state.block(BlockHeader::new(
        iroha_primitives::nonzero!(12_u64),
        None,
        None,
        1_000,
        0,
    ));
    let mut tx = block.transaction();
    let mut m = sample_mandate();
    m.root = *tx.network_id().as_bytes();
    let grant = AuthorizationV1 {
        activated_at: m.starts,
        ..authorization(&m, EconomicActionV1::Grant)
    };
    let malformed = AuthorizationV1 {
        certificate: [0; 32],
        ..grant
    };
    assert_eq!(records::advance(None, &malformed, &m), Err(R::Unauthorized));
    assert!(tx.world.economic_records.is_empty());
    let mut book = records::advance(None, &grant, &m).unwrap();
    book.revision = 9;
    book.administrator = Some(m.manager.clone());
    book.totals.administration = m.limits.administration;
    book.totals.custody = m.limits.administration;
    let mut setup = Changes::default();
    setup.put(key("book", m.facility), &book).unwrap();
    setup
        .put(key("mandate", grant.mandate), &(m.clone(), grant))
        .unwrap();
    setup
        .put(key("certificate", grant.certificate), &grant.mandate)
        .unwrap();
    setup.publish(&mut tx.world);
    let c = order(&m);
    let mut op = OperationV1 {
        facility: m.facility,
        mandate: grant.mandate,
        business: c.order,
        operation: [19; 32],
        prior: 0,
        action: ActionV1::Apply(c.clone()),
    };
    let prepare = |signer: &AccountId, operation: &OperationV1| {
        operations::prepare(&tx, signer, operation, 12, &mut Changes::default())
    };
    let prepared = prepare(&c.producer, &op).unwrap();
    assert_eq!(prepared.book.revision, 10);
    assert_eq!(prepared.book.terms.sequence, 1);
    assert!(matches!(
        prepare(&c.buyer, &op),
        Err(ExecutionAttemptError::Rejected(R::Unauthorized))
    ));
    op.facility = [42; 32];
    assert!(matches!(
        prepare(&c.producer, &op),
        Err(ExecutionAttemptError::Rejected(R::Pending))
    ));
    assert_eq!(
        head(&*tx.world, m.facility).unwrap(),
        Some((m.sequence, grant.mandate))
    );
    assert_eq!(
        records::current(&*tx.world, m.facility).unwrap(),
        Some(book)
    );
    assert!(
        tx.world
            .economic_records
            .get(&key("order", c.order))
            .is_none()
    );
    assert_eq!(add(u64::MAX, 1), Err(R::Overflow));
    assert_eq!(sub(0, 1), Err(R::Limit));
}

#[test]
fn selected_service_requires_its_active_interface_storage_and_qualified_authority() {
    use crate::{
        kura::Kura, query::store::LiveQueryStore, runtime::activate_additions_for_testing,
        state::State,
    };
    use iroha_data_model::block::{BlockHeader, consensus::SumeragiRootScope};
    use std::num::NonZeroU64;
    let world = crate::sumeragi::lanes::routing::test_support::world(SumeragiRootScope::Global);
    assert!(!installed(world.view().runtime_selection()));
    activate_additions_for_testing(&world, PARLIAMENT_ECONOMICS.module).unwrap();
    assert!(installed(world.view().runtime_selection()));
    // Activating Parliament may rebind the service to the new services profile.
    activate_additions_for_testing(
        &world,
        runtime::catalog::additions::PARLIAMENT_ANONYMOUS.module,
    )
    .unwrap();
    assert!(installed(world.view().runtime_selection()));
    activate_additions_for_testing(&world, PARLIAMENT_ECONOMICS.module).unwrap();
    let state = State::new_for_testing(
        world,
        Kura::blank_kura_for_testing(),
        LiveQueryStore::start_test(),
    );
    let mut block = state.block(BlockHeader::new(
        NonZeroU64::new(21).unwrap(),
        None,
        None,
        1000,
        0,
    ));
    let mut tx = block.transaction();
    let selection = tx.world.runtime_selection();
    assert!(installed(selection));
    let binding = selection
        .bindings
        .iter()
        .find(|binding| binding.wire_id == ExecuteEconomicOperationV1::WIRE_ID)
        .unwrap();
    for removed in [&binding.interface, &binding.implementation] {
        let mut missing = selection.clone();
        missing.active.retain(|id| id != removed);
        assert!(!installed(&missing));
    }
    let mut missing = selection.clone();
    missing.installed_storage = crate::runtime::founded_selection()
        .unwrap()
        .installed_storage;
    assert!(!installed(&missing));
    let mandate = sample_mandate();
    let fund = ExecuteEconomicOperationV1::new(&OperationV1 {
        facility: mandate.facility,
        mandate: mandate.id().unwrap(),
        business: mandate.facility,
        operation: [15; 32],
        prior: 1,
        action: ActionV1::FundAdministration,
    })
    .unwrap();
    let mut invalid = fund.clone();
    invalid.payload.push(0);
    assert_eq!(invalid.operation(), Err(R::InvalidTerms));
    assert!(invalid.execute(&mandate.manager, &mut tx).is_err());
    assert!(!tx.is_execution_deferred());
    assert!(tx.world.economic_records.is_empty());
    assert!(tx.world.assets.is_empty());

    let proposal = crate::governance::economic_authority::tests::example();
    let mut request = OperationV1 {
        facility: mandate.facility,
        mandate: [42; 32],
        business: mandate.facility,
        operation: [16; 32],
        prior: 0,
        action: ActionV1::CreateEconomicAttempt {
            proposal: frame(&proposal).unwrap(),
            attempt_sequence: 0,
        },
    };
    assert_eq!(
        super::super::parliament_anonymous::create_economic_attempt(
            &request,
            &mandate.manager,
            &mut tx,
        ),
        Err(Error::InvariantViolation(
            "economic proposal does not match the signed operation".into()
        ))
    );
    assert!(tx.world.parliament_anonymous_attempts.is_empty());
    assert!(tx.world.economic_records.is_empty());
    request.mandate = mandate.id().unwrap();
    let propose = ExecuteEconomicOperationV1::new(&request).unwrap();
    assert!(qualification::qualified_record().is_none());
    for instruction in [fund, propose] {
        assert_eq!(
            instruction.execute(&mandate.manager, &mut tx),
            Err(refused(R::Unauthorized))
        );
        assert!(tx.world.parliament_anonymous_attempts.is_empty());
        assert!(!tx.is_execution_deferred());
        assert_eq!(head(&*tx.world, mandate.facility).unwrap(), None);
        assert!(tx.world.economic_records.iter().next().is_none());
        assert!(tx.world.assets.iter().next().is_none());
    }
}

// Exercise the original mandate retained by operations::order even as the book advances.
#[derive(Clone)]
struct ApprovedOrder<'a> {
    terms: &'a MandateV1,
    book: Book,
    loan: Loan,
}

impl<'a> ApprovedOrder<'a> {
    fn new(terms: &'a MandateV1) -> Self {
        Self {
            terms,
            book: Book::new(terms).unwrap(),
            loan: approved_order(terms, u64::MAX),
        }
    }

    fn step(&mut self, signer: &AccountId, height: u64, action: ActionV1) -> Result<Vec<Cash>> {
        funding_step(
            &mut self.book,
            self.terms,
            &mut self.loan,
            signer,
            height,
            action,
        )
    }

    fn reserve(&mut self) {
        let provider = self.loan.c.service_provider.clone();
        assert_eq!(
            self.step(&provider, 19, ActionV1::Subscribe),
            Ok(vec![Cash::Lock(1_000)])
        );
        let manager = &self.terms.manager;
        self.step(manager, 20, ActionV1::Reserve).unwrap();
    }

    fn enact(&mut self, action: EconomicActionV1, height: u64) {
        let mut next = self.book.terms.clone();
        next.predecessor = Some(next.id().unwrap());
        next.sequence += 1;
        if action == EconomicActionV1::Amend {
            next.annex = [91; 32];
        }
        if action == EconomicActionV1::Transfer {
            next.manager = actor(15);
        }
        let mut auth = authorization(&next, action);
        auth.activated_at = height;
        auth.certificate = digest(&next).unwrap();
        auth.validate(&next).unwrap();
        self.book.successor(&auth, &next).unwrap();
    }
}

#[test]
fn loan_rejects_purchase_and_stabilization_before_funding() {
    for funding in [FundingV1::Purchase, FundingV1::Stabilization] {
        let mut m = sample_mandate();
        m.funding = funding;
        let c = order(&m);
        assert_eq!(
            Loan::open(c.clone(), &m, &c.producer, 12),
            Err(R::Unauthorized)
        );
    }
}

#[test]
fn reserved_order_survives_review_amendment_and_resume_but_not_transfer() {
    let mut m = sample_mandate();
    m.review = 20;
    let mut case = ApprovedOrder::new(&m);
    case.reserve();
    let c = case.loan.c.clone();
    case.enact(EconomicActionV1::Amend, 21);
    case.step(&c.producer, 22, ActionV1::Deposit).unwrap();
    case.enact(EconomicActionV1::Suspend, 23);
    assert_eq!(case.step(&c.buyer, 24, ActionV1::Deposit), Err(R::Closed));
    case.enact(EconomicActionV1::Resume, 25);
    case.step(&c.buyer, 26, ActionV1::Deposit).unwrap();

    let mut handoff = case.clone();
    handoff.enact(EconomicActionV1::Terminate, 27);
    handoff.enact(EconomicActionV1::Transfer, 28);
    assert_eq!(
        handoff.step(&m.manager, 29, ActionV1::Start),
        Err(R::Closed)
    );
    assert_eq!(
        case.step(&m.manager, 29, ActionV1::Start),
        Ok(vec![Cash::Pay(c.supplier, 400)])
    );
}

#[test]
fn unstarted_order_refunds_all_holds_when_start_lapses() {
    let m = sample_mandate();
    let mut case = ApprovedOrder::new(&m);
    case.reserve();
    let c = case.loan.c.clone();
    case.step(&c.producer, 21, ActionV1::Deposit).unwrap();
    case.step(&c.buyer, 22, ActionV1::Deposit).unwrap();
    assert_eq!(
        case.step(&c.producer, 50, ActionV1::Expire),
        Err(R::Pending)
    );
    assert_eq!(case.step(&m.manager, 51, ActionV1::Start), Err(R::Expired));
    assert_eq!(
        case.step(&c.producer, 51, ActionV1::Expire),
        Ok(vec![
            Cash::Pay(c.service_provider.clone(), 800),
            Cash::Pay(c.producer.clone(), 200),
            Cash::Pay(c.buyer, 200),
            Cash::Pay(c.service_provider.clone(), 200),
        ])
    );
    assert_eq!(case.loan.stage, StageV1::Closed);
    assert_eq!((case.book.totals.undrawn, case.book.totals.at_risk), (0, 0));
}

#[test]
fn settlement_expiry_requires_passing_the_inclusive_claim_deadline() {
    let m = sample_mandate();
    let mut case = ApprovedOrder::new(&m);
    case.reserve();
    let c = case.loan.c.clone();
    case.step(&c.producer, 21, ActionV1::Deposit).unwrap();
    case.step(&c.buyer, 22, ActionV1::Deposit).unwrap();
    case.step(&m.manager, 23, ActionV1::Start).unwrap();
    let claim = c.schedule[0];
    let reconcile = |status| ActionV1::Reconcile {
        claim: claim.id,
        status,
        evidence: [119; 32],
    };
    case.step(&m.custodian, 30, reconcile(FinalityV1::Pending))
        .unwrap();
    for height in [49, 50] {
        assert_eq!(
            case.step(&m.custodian, height, reconcile(FinalityV1::Expired)),
            Err(R::Pending)
        );
    }
    case.clone()
        .step(&m.custodian, 50, reconcile(FinalityV1::Covered))
        .unwrap();
    assert_eq!(
        case.step(&c.producer, 51, ActionV1::Expire),
        Err(R::Pending)
    );
    case.step(&m.custodian, 51, reconcile(FinalityV1::Expired))
        .unwrap();
    assert_eq!(
        case.step(&c.producer, 51, ActionV1::Expire),
        Ok(vec![Cash::Pay(c.service_provider.clone(), 500)])
    );
    assert_eq!(
        (case.loan.stage, case.loan.undrawn),
        (StageV1::Working, 300)
    );
}

fn g02_observation(m: &MandateV1, quarter: u64, budget: u64) -> ObservationV1 {
    let available_at = m.starts + quarter * m.limits.period;
    ObservationV1 {
        publisher: digest(&m.publisher).unwrap(),
        units: [2; 32],
        evidence: [3; 32],
        quarter,
        version: 1,
        available_at,
        expires_at: available_at + m.limits.period,
        disputed: false,
        cash_basket: 100,
        // The policy fixes the annual quota at the trailing output.
        trailing: budget * 4,
        living_bp: 0,
        average_bp: 0,
        loss_bp: 0,
        gap_bp: 0,
        depth: 1,
        realizable: 0,
        required: 0,
    }
}

fn g02_headroom(book: &Book, height: u64, room: u64) {
    let m = &book.terms;
    let mut c = order(m);
    c.quote_until = height - 1;
    c.title_until = m.expires;
    c.due = m.expires;
    c.schedule.truncate(1);
    c.schedule[0].earliest = height + 1;
    c.schedule[0].deadline = height + 2;
    for amount in [room, room + 1] {
        if amount == 0 {
            continue;
        }
        c.principal = amount;
        c.schedule[0].amount = amount;
        let expected = if amount == room {
            Ok(())
        } else {
            Err(R::Limit)
        };
        assert_eq!(book.clone().reserve(m, &c, 0, height), expected);
    }
}

#[test]
fn g02_only_released_draws_carry_across_periods_in_both_expiry_orders() {
    use ActionV1::*;
    let mut m = sample_mandate();
    m.funding = FundingV1::Productive;
    m.limits.gross_issue = 1_000;
    m.limits.period_issue = 80;
    m.path = Some(guidance::PathPolicyV1 {
        publisher: digest(&m.publisher).unwrap(),
        units: [2; 32],
        target: 1_000,
        coefficient_bp: 10_000,
        floor_bp: 10_000,
        cap_bp: 10_000,
        living_ceiling_bp: 400,
        average_ceiling_bp: 200,
        loss_ceiling_bp: 1_000,
        band_bp: 20,
        cut_bp: 5_000,
        brake_start_bp: 200,
        pause_bp: 500,
        coverage_target_bp: None,
        minimum_depth: 1,
    });
    let mut c = order(&m);
    c.own = 0;
    c.deposits = 0;
    c.principal = 120;
    c.due = 300;
    c.title_until = 209;
    c.schedule[0].amount = 50;
    c.schedule[1].amount = 70;
    c.schedule[1].earliest = 109;
    c.schedule[1].deadline = 209;
    // One order can span quarters, but an individual claim cannot.
    assert_eq!(c.validate(&m), Err(R::InvalidTerms));
    c.schedule[1].earliest = 110;
    let mut book = Book::new(&m).unwrap();
    book.observe(g02_observation(&m, 0, 80), 10).unwrap();
    let loan = quoted_order(&m, &c, c.title_until, 0, 0);
    let mut case = ApprovedOrder {
        terms: &m,
        book,
        loan: approve_quotes(&m, loan),
    };
    assert!(
        case.step(&c.service_provider, 19, Subscribe)
            .unwrap()
            .is_empty()
    );
    case.step(&m.manager, 20, Reserve).unwrap();
    case.step(&m.manager, 21, Start).unwrap();
    let release = |case: &mut ApprovedOrder<'_>, claim: ClaimV1, height| {
        let proof = ReleaseV1 {
            claim: claim.id,
            condition: claim.condition,
            inspection: [116; 32],
            accepted: true,
        };
        case.step(&c.inspector, height, Inspect(proof)).unwrap();
        let settlement = Reconcile {
            claim: claim.id,
            status: FinalityV1::Covered,
            evidence: [117; 32],
        };
        case.step(&m.custodian, height, settlement).unwrap();
        assert_eq!(
            case.step(&m.manager, height, Release(claim.id)).unwrap(),
            [Cash::Issue(c.supplier.clone(), claim.amount)]
        );
        assert_eq!(
            case.step(&c.producer, height, Repay(claim.amount)).unwrap(),
            [Cash::Lock(claim.amount), Cash::Retire(claim.amount)]
        );
    };
    release(&mut case, c.schedule[0], 30);
    g02_headroom(&case.book, 31, 30);
    // A higher revised quota still cannot reopen the 50 issued and repaid.
    let mut revised = case.book.clone();
    let mut higher = g02_observation(&m, 0, 100);
    higher.version = 2;
    revised.observe(higher, 32).unwrap();
    g02_headroom(&revised, 33, 30);

    let zero = g02_observation(&m, 1, 0);
    let next = g02_observation(&m, 2, 50);
    case.book.observe(zero, 110).unwrap();
    g02_headroom(&case.book, 111, 0);
    let mut before = case.clone();
    before.step(&c.producer, 210, Expire).unwrap();
    before.book.observe(next, 210).unwrap();
    let mut after = case.clone();
    after.book.observe(next, 210).unwrap();
    after.step(&c.producer, 210, Expire).unwrap();
    assert_eq!(before.book, after.book);
    assert_eq!(before.loan, after.loan);
    g02_headroom(&after.book, 211, 50);

    // The protected Q2 draw survives zero guidance. Repayment burns the money
    // but cannot reverse the draw. A carry of 70 consumes 50 in Q3 and 20 in Q4.
    release(&mut case, c.schedule[1], 209);
    let mut book = case.book;
    assert_eq!((book.totals.issued, book.totals.retired), (120, 120));
    book = read_frame(&frame(&book).unwrap()).unwrap();
    book.observe(next, 210).unwrap();
    g02_headroom(&book, 211, 0);
    book.observe(g02_observation(&m, 3, 60), 310).unwrap();
    g02_headroom(&book, 311, 40);
}
