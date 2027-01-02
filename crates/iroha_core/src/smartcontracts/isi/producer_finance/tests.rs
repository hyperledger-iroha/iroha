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

/// The producer's own order identity at this facility.
fn filed(m: &MandateV1, salt: u8) -> Id {
    order_id(m.facility, digest(&actor(6)).unwrap(), [salt; 16])
}

fn order(m: &MandateV1) -> CommitmentV1 {
    let mut providers = vec![actor(11), actor(12)];
    providers.sort();
    CommitmentV1 {
        mandate: m.id().unwrap(),
        order: filed(m, 101),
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
        deposits: vec![(actor(7), 200)],
        principal: 800,
        dealer: 600,
        providers,
        service_provider: actor(11),
        schedule: vec![
            ClaimV1 {
                id: [10; 32],
                condition: [110; 32],
                junior: 0,
                settlement: None,
                amount: 500,
                earliest: 30,
                deadline: 50,
            },
            ClaimV1 {
                id: [11; 32],
                condition: [111; 32],
                junior: 0,
                settlement: None,
                amount: 300,
                earliest: 40,
                deadline: 80,
            },
        ],
    }
}

fn economic_world() -> crate::state::World {
    use crate::runtime::{
        activate_additions_for_testing, catalog::additions::PARLIAMENT_ANONYMOUS,
    };
    use iroha_data_model::block::consensus::SumeragiRootScope;

    let world = crate::sumeragi::lanes::routing::test_support::world(SumeragiRootScope::Global);
    assert!(!installed(world.view().runtime_selection()));
    activate_additions_for_testing(&world, PARLIAMENT_ANONYMOUS.module).unwrap();
    activate_additions_for_testing(&world, PARLIAMENT_ECONOMICS.module).unwrap();
    world
}

#[test]
fn installing_the_table_alone_grants_no_economic_authority() {
    let world = economic_world();
    let selection = world.view().runtime_selection().clone();
    assert!(installed(&selection));
    let binding = selection
        .bindings
        .iter()
        .find(|b| b.wire_id == ExecuteEconomicOperationV1::WIRE_ID)
        .unwrap();
    let mut incomplete = selection.clone();
    incomplete.installed_storage.clear();
    assert!(!installed(&incomplete));
    for id in [binding.implementation, binding.interface] {
        let mut incomplete = selection.clone();
        incomplete.active.retain(|active| *active != id);
        assert!(!installed(&incomplete));
    }
    let mut wrong_profile = selection.clone();
    wrong_profile.services_profile = selection.kernel;
    assert!(!installed(&wrong_profile));
    let mut unbound = selection.clone();
    unbound
        .bindings
        .retain(|b| b.wire_id != ExecuteEconomicOperationV1::WIRE_ID);
    assert!(!installed(&unbound));

    let mut wrong_interface = selection.clone();
    let entry = wrong_interface
        .bindings
        .iter_mut()
        .find(|b| b.wire_id == ExecuteEconomicOperationV1::WIRE_ID)
        .unwrap();
    entry.interface = binding.implementation;
    assert!(!installed(&wrong_interface));
}

#[test]
fn rejected_economic_attempts_leave_the_book_and_parliament_unchanged() {
    use crate::{kura::Kura, query::store::LiveQueryStore, state::State};
    use iroha_data_model::{
        block::BlockHeader,
        governance::{
            anonymous_ballot::anonymous_governance_attempt_id_v1,
            types::{ProposalContentId, ProposalKind},
        },
    };

    let state = State::new_for_testing(
        economic_world(),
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
    let proposal = crate::governance::economic_authority::tests::example();
    let kind = ProposalKind::EconomicMandate(Box::new(proposal.clone()));
    let content = ProposalContentId::derive_v1(&kind);
    let attempt_id = |sequence| anonymous_governance_attempt_id_v1(content, sequence).into_bytes();
    let op = OperationV1 {
        facility: m.facility,
        mandate: [42; 32],
        business: m.facility,
        operation: attempt_id(0),
        prior: 0,
        action: ActionV1::CreateEconomicAttempt {
            proposal: frame(&proposal).unwrap(),
            attempt_sequence: 0,
        },
    };
    let request = ExecuteEconomicOperationV1::new(&op).unwrap();
    let vault = m.custody();
    assert_eq!(require(&vault, &vault), Err(R::Unauthorized));
    assert_eq!(
        request.clone().execute(&vault, &mut tx),
        Err(refusal(R::Unauthorized))
    );
    assert_eq!(
        request.clone().execute(&m.manager, &mut tx),
        Err(refusal(R::Stale))
    );
    // A recused officer cannot sign for the named proposer.
    let bound = OperationV1 {
        mandate: m.id().unwrap(),
        ..op
    };
    assert_eq!(
        ExecuteEconomicOperationV1::new(&bound)
            .unwrap()
            .execute(&m.auditor, &mut tx),
        Err(Error::InvariantViolation(
            "economic proposal signed by another account".into()
        ))
    );
    // A different retry is a new operation on the same proposal lineage. Neither
    // the original attempt nor a digest of the motion alone can name the retry.
    let mut retry = OperationV1 {
        action: ActionV1::CreateEconomicAttempt {
            proposal: frame(&proposal).unwrap(),
            attempt_sequence: 1,
        },
        ..bound
    };
    for reused in [attempt_id(0), digest(&proposal).unwrap()] {
        retry.operation = reused;
        assert_eq!(
            ExecuteEconomicOperationV1::new(&retry)
                .unwrap()
                .execute(&m.manager, &mut tx),
            Err(refusal(R::Stale))
        );
    }
    // With the correct identifier, Parliament still enforces the predecessor.
    retry.operation = attempt_id(1);
    assert_eq!(
        ExecuteEconomicOperationV1::new(&retry)
            .unwrap()
            .execute(&m.manager, &mut tx),
        Err(Error::InvariantViolation(
            "an anonymous Parliament retry requires its exact predecessor".into()
        ))
    );
    let mut invalid = request;
    invalid.payload.push(0);
    assert_eq!(
        invalid.execute(&m.manager, &mut tx),
        Err(refusal(R::InvalidTerms))
    );
    assert!(!tx.is_execution_deferred());
    assert!(tx.world.economic_records.is_empty());
    assert!(tx.world.parliament_anonymous_attempts.is_empty());
    assert_eq!(transaction_head(&tx.world, m.facility), Ok(None));

    let mut book = Book::new(&m).unwrap();
    book.revision = 9;
    let row = encode(&book).unwrap();
    tx.world
        .economic_records
        .insert(key("book", m.facility), row.clone());
    assert_eq!(
        transaction_head(&tx.world, m.facility),
        Ok(Some((m.sequence, m.id().unwrap())))
    );
    tx.world.economic_records.insert(key("book", [42; 32]), row);
    assert_eq!(transaction_head(&tx.world, [42; 32]), Err(R::Evidence));
    tx.world
        .economic_records
        .insert(key("book", m.facility), vec![0]);
    assert!(transaction_head(&tx.world, m.facility).is_err());
}

#[test]
fn subscribed_funding_refuses_issuance_guidance() {
    let mandate = sample_mandate();
    let mut book = Book::new(&mandate).unwrap();
    let before = book.clone();
    assert_eq!(
        book.observe(observation(&mandate), 10),
        Err(R::Unauthorized)
    );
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
    let mandate = sample_mandate();
    let mut book = Book::new(&mandate).unwrap();
    book.reserve(&mandate, &order(&mandate), 200, 20).unwrap();
    let totals = book.totals;
    let (mandate, auth) = change(&mandate, EconomicActionV1::Suspend, 21);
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
fn release_windows_include_the_boundaries_and_stop_at_the_first_expiry() {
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

/// Run the same reducer on fresh Norito copies, applying only successful transitions.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Pilot {
    b: Book,
    loan: Loan,
    supplier: u64,
    original: MandateV1,
    number: u8,
    history: Vec<(AccountId, u64, OperationV1, Vec<Cash>)>,
}

fn productive() -> MandateV1 {
    let mut m = sample_mandate();
    m.funding = FundingV1::Productive;
    m.limits.period_issue = 1000;
    m.limits.gross_issue = 1500;
    m.path = Some(guidance::PathPolicyV1 {
        publisher: digest(&m.publisher).unwrap(),
        units: [44; 32],
        target: 8000,
        coefficient_bp: 10000,
        floor_bp: 0,
        cap_bp: 10000,
        living_ceiling_bp: 400,
        average_ceiling_bp: 400,
        loss_ceiling_bp: 400,
        band_bp: 100,
        cut_bp: 10000,
        brake_start_bp: 200,
        pause_bp: 1000,
        coverage_target_bp: Some(10000),
        minimum_depth: 1,
        reserves: guidance::ReserveTermsV1 {
            junior_floor: 100,
            junior_buffer: 100,
            cash_floor: 100,
            cash_buffer: 100,
            protection_floor: 100,
            recovery_closes: 1,
            yellow_bp: 5000,
        },
    });
    m
}

fn observation(m: &MandateV1) -> guidance::ObservationV1 {
    guidance::ObservationV1 {
        publisher: digest(&m.publisher).unwrap(),
        units: [44; 32],
        evidence: [45; 32],
        quarter: 0,
        version: 1,
        available_at: 10,
        expires_at: 90,
        disputed: false,
        cash_basket: 1,
        trailing: 4000,
        living_bp: 0,
        average_bp: 0,
        loss_bp: 0,
        gap_bp: 0,
        depth: 100,
        realizable: 100,
        required: 100,
        capital: guidance::CapitalV1 {
            cash: 1400,
            earmarks: 100,
            marked: 300,
            senior: 800,
            arrears: 10,
            coupon: 20,
            queued: 20,
            protection: 200,
            surplus: 0,
            import_gap: 0,
            healthy: true,
            resolution: false,
        },
        fresh_exits: 0,
    }
}

impl Pilot {
    fn new(m: MandateV1) -> Self {
        let mut b = Book::new(&m).unwrap();
        if m.funding == FundingV1::Productive {
            b.observe(observation(&m), 10).unwrap();
        }
        let loan = Loan::open(order(&m), &m, &actor(6), 10).unwrap();
        Self {
            b,
            loan,
            supplier: 0,
            original: m,
            number: 0,
            history: Vec::new(),
        }
    }
    fn step(&mut self, signer: u8, h: u64, action: ActionV1) -> Result<Vec<Cash>> {
        let mut b: Book =
            norito::decode_canonical(&norito::encode_canonical(&self.b).unwrap()).unwrap();
        let mut loan: Loan =
            norito::decode_canonical(&norito::encode_canonical(&self.loan).unwrap()).unwrap();
        assert_eq!(loan, self.loan);
        assert_eq!(b, self.b);
        let op = OperationV1 {
            facility: self.original.facility,
            business: loan.c.order,
            mandate: loan.c.mandate,
            prior: loan.revision,
            operation: [self.number + 1; 32],
            action,
        };
        let op = read_frame(&frame(&op)?)?;
        let mut movements = Vec::new();
        loan.step(
            &mut b,
            &self.original,
            &actor(signer),
            &op,
            h,
            &mut movements,
        )?;
        account_cash(&mut b, &movements)?;
        loan.revision += 1;
        assert_eq!(loan.custody(&self.original)?, b.totals.custody);
        for leg in &movements {
            if let Cash::Pay(to, n) | Cash::Issue(to, n) = leg
                && to == &loan.c.supplier
            {
                self.supplier += *n;
            }
        }
        self.history.push((actor(signer), h, op, movements.clone()));
        self.number += 1;
        self.b = b;
        self.loan = loan;
        Ok(movements)
    }
    fn quote(&self) -> QuoteV1 {
        QuoteV1 {
            application: digest(&self.loan.c).unwrap(),
            group: [37; 32],
            dealer: 600,
            protection: 200,
            fee: self.original.limits.fee,
            valid_until: 29,
            rights: self.loan.c.rights,
            evidence: [77; 32],
            fx: None,
        }
    }
    fn select(&mut self) {
        self.select_with(self.quote());
    }
    fn select_with(&mut self, quote: QuoteV1) {
        self.approve_with(quote);
        self.step(11, 19, ActionV1::Subscribe).unwrap();
    }
    fn approve_with(&mut self, quote: QuoteV1) {
        self.step(11, 12, ActionV1::Quote(quote)).unwrap();
        self.step(12, 13, ActionV1::Refuse([20; 32])).unwrap();
        self.step(6, 16, ActionV1::Choose(actor(11))).unwrap();
        let selection = self.loan.selection().unwrap();
        for i in [7, 8, 9, 2, 3] {
            self.step(
                i,
                18,
                ActionV1::Approve {
                    selection,
                    evidence: [i; 32],
                },
            )
            .unwrap();
        }
    }
    fn boats(m: MandateV1) -> Self {
        let mut pilot = Self::new(m.clone());
        let mut c = order(&m);
        c.deposits = (13..=16).map(|i| (actor(i), 50)).collect();
        c.deposits.sort();
        pilot.loan = Loan::open(c, &m, &actor(6), 10).unwrap();
        pilot
    }
    fn start(&mut self) {
        self.select();
        self.step(1, 20, ActionV1::Reserve).unwrap();
        self.step(6, 21, ActionV1::Deposit).unwrap();
        assert_eq!(self.step(1, 21, ActionV1::Start), Err(R::Pending));
        for payer in [7, 13, 14, 15, 16] {
            if let Some((_, amount)) = self
                .loan
                .c
                .deposits
                .iter()
                .find(|(a, _)| *a == actor(payer))
                .cloned()
            {
                assert_eq!(
                    self.step(payer, 22, ActionV1::Deposit).unwrap(),
                    vec![Cash::Lock(amount)]
                );
            }
        }
        self.step(1, 23, ActionV1::Start).unwrap();
        assert_eq!(self.supplier, 400);
    }
    fn prove(&mut self, i: u8, h: u64) {
        self.step(9, h, ActionV1::Inspect(proof(i, true))).unwrap();
        self.step(
            2,
            h,
            ActionV1::Reconcile {
                claim: [i; 32],
                status: FinalityV1::Covered,
                evidence: [i + 2; 32],
            },
        )
        .unwrap();
    }
    fn release_all(&mut self) {
        self.start();
        for (i, h) in [(10, 30), (11, 40)] {
            self.prove(i, h);
            self.step(1, h, ActionV1::Release([i; 32])).unwrap();
        }
        assert_eq!(self.supplier, 1200);
        assert_eq!(self.b.totals.outstanding, 800);
    }
}

fn proof(i: u8, accepted: bool) -> ReleaseV1 {
    ReleaseV1 {
        claim: [i; 32],
        condition: [100 + i; 32],
        inspection: [i; 32],
        accepted,
    }
}

#[test]
fn i18_only_the_selected_provider_can_fund_the_approved_order() {
    let m = sample_mandate();
    let c = order(&m);
    assert_eq!(
        Loan::open(c.clone(), &m, &c.buyer, m.starts),
        Err(R::Unauthorized)
    );
    let mut p = Pilot::new(m);
    let quote = p.quote();
    let alternative = QuoteV1 {
        group: [22; 32],
        evidence: [23; 32],
        protection: 100,
        fee: 20,
        ..quote
    };
    assert_eq!(p.step(11, 14, ActionV1::Quote(quote)), Ok(vec![]));
    assert_eq!(p.step(12, 15, ActionV1::Quote(alternative)), Ok(vec![]));
    assert_eq!(p.step(6, 16, ActionV1::Choose(actor(11))), Ok(vec![]));
    assert_eq!(p.step(11, 17, ActionV1::Subscribe), Err(R::Pending));
    let selection = p.loan.selection().unwrap();
    for signer in [7, 8, 9, 2, 3] {
        let approval = ActionV1::Approve {
            selection,
            evidence: digest(&actor(signer)).unwrap(),
        };
        assert_eq!(p.step(signer, 18, approval), Ok(vec![]));
    }
    assert_eq!(p.step(12, 19, ActionV1::Subscribe), Err(R::Unauthorized));
    assert_eq!(
        p.step(11, 19, ActionV1::Subscribe),
        Ok(vec![Cash::Lock(1_000)])
    );
    assert_eq!(p.step(1, 20, ActionV1::Reserve), Ok(vec![]));
    assert_eq!(p.loan.stage, StageV1::Reserved);
    assert_eq!((p.loan.undrawn, p.loan.protection), (800, 200));
    assert_eq!((p.b.totals.undrawn, p.b.totals.at_risk), (800, 600));
    assert_eq!((p.b.totals.issued, p.b.totals.reserved_issue), (0, 0));
    assert_eq!(read_frame::<Loan>(&frame(&p.loan).unwrap()), Ok(p.loan));
    assert_eq!(read_frame::<Book>(&frame(&p.b).unwrap()), Ok(p.b));
}

#[test]
fn i18_funded_and_issued_settle_once_with_two_separate_proofs() {
    for m in [sample_mandate(), productive()] {
        let issued = m.funding == FundingV1::Productive;
        let mut p = Pilot::boats(m);
        p.start();
        assert_eq!(p.b.totals.issued, 0);
        assert_eq!(p.b.totals.reserved_issue, if issued { 800 } else { 0 });
        let before = p.clone();
        assert_eq!(p.step(1, 29, ActionV1::Release([10; 32])), Err(R::Pending));
        assert_eq!(
            p.step(9, 30, ActionV1::Release([10; 32])),
            Err(R::Unauthorized)
        );
        assert_eq!(p.step(1, 30, ActionV1::Release([10; 32])), Err(R::Evidence));
        assert_eq!(p, before);
        p.prove(10, 30);
        p.step(1, 30, ActionV1::Release([10; 32])).unwrap();
        assert_eq!(p.supplier, 900);
        assert_eq!(p.b.totals.issued, if issued { 500 } else { 0 });
        assert_eq!(
            p.step(1, 31, ActionV1::Release([10; 32])),
            Err(R::Duplicate)
        );
        p.prove(11, 40);
        p.step(1, 40, ActionV1::Release([11; 32])).unwrap();
        assert!(p.step(1, 41, ActionV1::Release([11; 32])).is_err());
        p.step(7, 60, ActionV1::Repay(800)).unwrap();
        p.step(6, 61, ActionV1::PayFee).unwrap();
        assert!(p.step(6, 62, ActionV1::PayFee).is_err());
        let t = p.b.totals;
        assert_eq!(
            (
                t.custody,
                t.fees,
                t.outstanding,
                t.at_risk,
                t.issued,
                t.retired
            ),
            (
                0,
                40,
                0,
                0,
                if issued { 800 } else { 0 },
                if issued { 800 } else { 0 }
            )
        );
        assert_eq!(t.returned, if issued { 0 } else { 800 });
        assert_eq!(2200 - 1200 - t.released - t.fees, 160);
        assert_eq!(p.loan.stage, StageV1::Closed);
    }
}

#[test]
fn i18_workout_and_administration_expiry_need_a_later_height() {
    let mut m = sample_mandate();
    m.expires = u64::MAX - 1;
    m.limits.term_blocks = u64::MAX;
    let mut c = order(&m);
    c.due = u64::MAX;
    assert_eq!(
        Loan::open(c.clone(), &m, &actor(6), 10),
        Err(R::InvalidTerms)
    );
    c.due -= 1;
    let mut p = Pilot::new(m.clone());
    p.loan = Loan::open(c, &m, &actor(6), 10).unwrap();
    p.release_all();
    let workout = ActionV1::Workout([1; 32]);
    assert_eq!(p.step(1, u64::MAX - 1, workout.clone()), Err(R::Pending));
    p.step(1, u64::MAX, workout).unwrap();
    assert_eq!(p.loan.stage, StageV1::Workout);

    let mut book = Book::new(&m).unwrap();
    let cash = book.fund_administration(&m.manager).unwrap();
    account_cash(&mut book, &cash).unwrap();
    assert_eq!(
        book.close_administration(&actor(7), m.expires, false),
        Err(R::Pending)
    );
    let refund = book
        .close_administration(&actor(7), u64::MAX, false)
        .unwrap();
    assert_eq!(refund, Cash::Refund(m.manager, 180));
    account_cash(&mut book, &[refund]).unwrap();
    assert_eq!(book.totals.custody, 0);
}

#[test]
fn custody_checks_the_final_range_and_every_intermediate_debit() {
    let mut b = Book::new(&sample_mandate()).unwrap();
    assert_eq!(
        account_cash(&mut b, &[Cash::Retire(1), Cash::Lock(1)]),
        Err(R::Limit)
    );
    account_cash(&mut b, &[Cash::Lock(u64::MAX)]).unwrap();
    assert_eq!(account_cash(&mut b, &[Cash::Lock(1)]), Err(R::Overflow));
    account_cash(&mut b, &[Cash::Lock(1), Cash::Retire(1)]).unwrap();
    assert_eq!(b.totals.custody, u64::MAX);
}

#[test]
fn i18_unreserved_fees_compete_with_paid_fees_for_the_last_unit() {
    for mut m in [sample_mandate(), productive()] {
        m.limits.fee = u64::MAX;
        let mut a = Pilot::new(m.clone());
        // Leave exactly the quoted headroom after previous paid fees.
        a.b.totals.fees = 1;
        a.select_with(QuoteV1 {
            fee: u64::MAX - 1,
            ..a.quote()
        });
        assert_eq!(a.b.pending_fees, u64::MAX - 1);
        assert_eq!(a.b.totals.fees, 1);

        let mut b = Pilot::new(m.clone());
        let mut c = order(&m);
        c.order = filed(&m, 200);
        c.title = [201; 32];
        c.schedule[0].id = [202; 32];
        c.schedule[1].id = [203; 32];
        b.loan = Loan::open(c, &m, &actor(6), 10).unwrap();
        b.approve_with(QuoteV1 {
            fee: 1,
            valid_until: 30,
            ..b.quote()
        });
        b.b = a.b.clone();
        let before = b.clone();
        assert_eq!(b.step(11, 19, ActionV1::Subscribe), Err(R::Overflow));
        assert_eq!(b, before);
        a.step(8, 30, ActionV1::Expire).unwrap();
        assert_eq!((a.b.pending_fees, a.b.totals.fees), (0, 1));
        b.b = a.b;
        b.step(11, 30, ActionV1::Subscribe).unwrap();
        assert_eq!((b.b.pending_fees, b.b.totals.fees), (1, 1));
    }
}

#[test]
fn i18_amendment_preserves_earned_fee_capacity_at_original_price() {
    let mut p = Pilot::new(sample_mandate());
    p.release_all();
    let (mut next, mut auth) = change(&p.original, EconomicActionV1::Amend, 41);
    next.limits.fee = 0;
    auth.mandate = next.id().unwrap();
    p.b.successor(&auth, &next).unwrap();
    p.step(7, 60, ActionV1::Repay(800)).unwrap();
    assert_eq!((p.b.pending_fees, p.b.totals.fees), (40, 0));
    p.step(7, 61, ActionV1::PayFee).unwrap();
    assert_eq!((p.b.pending_fees, p.b.totals.fees), (0, 40));
}

#[test]
fn i18_buyer_can_fund_the_final_fee_after_sunset_only_after_principal() {
    for m in [sample_mandate(), productive()] {
        let mut p = Pilot::boats(m.clone());
        p.release_all();
        let before = p.clone();
        assert_eq!(p.step(7, 50, ActionV1::PayFee), Err(R::Closed));
        assert_eq!(p, before);
        p.step(7, 60, ActionV1::Repay(800)).unwrap();
        assert_eq!(p.loan.stage, StageV1::Current);
        let before = p.clone();
        for signer in [1, 8, 11, 13] {
            assert_eq!(
                p.step(signer, m.expires + 1, ActionV1::PayFee),
                Err(R::Unauthorized)
            );
        }
        assert_eq!(p, before);
        assert_eq!(
            p.step(7, m.expires + 1, ActionV1::PayFee).unwrap(),
            vec![Cash::Lock(40), Cash::Pay(actor(11), 40)]
        );
        assert_eq!(p.loan.stage, StageV1::Closed);
        assert_eq!(p.b.totals.custody, 0);
        assert_eq!(p.b.totals.fees, 40);
        assert_eq!(p.step(6, m.expires + 2, ActionV1::PayFee), Err(R::Closed));
    }
}

#[test]
fn i18_unreserved_subscription_expires_only_after_the_last_lawful_height() {
    for mut m in [sample_mandate(), productive()] {
        for (last, review) in [(30, 450), (24, 24)] {
            m.review = review;
            let mut p = Pilot::new(m.clone());
            let mut c = order(&m);
            c.title_until = u64::MAX;
            p.loan = Loan::open(c, &m, &actor(6), 10).unwrap();
            let mut unselected = p.clone();
            assert_eq!(unselected.step(8, last, ActionV1::Expire), Err(R::Pending));
            assert!(
                unselected
                    .step(8, last + 1, ActionV1::Expire)
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(unselected.loan.stage, StageV1::Closed);
            p.select_with(QuoteV1 {
                valid_until: u64::MAX,
                ..p.quote()
            });
            let before = p.clone();
            assert_eq!(p.step(8, last, ActionV1::Expire), Err(R::Pending));
            assert_eq!(p, before);
            let mut on_time = p.clone();
            on_time.step(1, last, ActionV1::Reserve).unwrap();
            assert_eq!(on_time.loan.stage, StageV1::Reserved);
            assert_eq!(
                p.step(1, last + 1, ActionV1::Reserve),
                Err(if last == 30 { R::Expired } else { R::Closed })
            );
            let held = if m.path.is_some() { 200 } else { 1000 };
            assert_eq!(p.b.totals.custody, held);
            assert_eq!(
                p.step(8, last + 1, ActionV1::Expire).unwrap(),
                vec![Cash::Refund(actor(11), held)]
            );
            assert_eq!(p.loan.stage, StageV1::Closed);
            assert_eq!(p.b.totals, TotalsV1::default());
            assert_eq!(p.step(8, last + 2, ActionV1::Expire), Err(R::Closed));
        }
    }
}

#[test]
fn i18_reject_changed_rights_missing_dealer_and_stale_quote() {
    let mut p = Pilot::new(sample_mandate());
    let mut q = p.quote();
    q.rights = [55; 32];
    assert_eq!(p.step(11, 11, ActionV1::Quote(q)), Err(R::Conflict));
    let mut q = p.quote();
    q.dealer = 599;
    assert_eq!(p.step(11, 11, ActionV1::Quote(q)), Err(R::Evidence));
    assert_eq!(p.step(11, 16, ActionV1::Quote(p.quote())), Err(R::Expired));
    p.step(6, 17, ActionV1::Decline).unwrap();
    assert_eq!(p.b.totals, TotalsV1::default());
}

#[test]
fn i18_loss_and_late_recovery_never_restore_the_ceiling() {
    let mut p = Pilot::new(productive());
    p.release_all();
    assert_eq!(p.step(1, 150, ActionV1::Workout([1; 32])), Err(R::Pending));
    p.step(1, 151, ActionV1::Workout([1; 32])).unwrap();
    let loss = ActionV1::WriteOff(RecoveryV1 {
        outstanding: 800,
        protected: 200,
        valuation: [2; 32],
    });
    assert_eq!(p.step(1, 152, loss.clone()), Err(R::Unauthorized));
    p.step(3, 152, loss).unwrap();
    assert_eq!(p.b.pending_fees, 0);
    let t = p.b.totals;
    assert_eq!(
        (
            t.realized,
            t.at_risk,
            t.issued - t.retired,
            t.outstanding,
            t.fees
        ),
        (600, 0, 600, 0, 0)
    );
    let loss = [p.number; 32];
    p.step(7, 154, ActionV1::Recover { loss, amount: 300 })
        .unwrap();
    assert_eq!(p.b.totals.realized, 600);
    assert_eq!(p.b.totals.recovered, 300);
    assert_eq!(p.b.totals.retired, 500);
    assert_eq!(
        p.step(7, 155, ActionV1::Recover { loss, amount: 301 }),
        Err(R::Limit)
    );
    p.step(7, 156, ActionV1::Recover { loss, amount: 300 })
        .unwrap();
    assert_eq!(p.loan.stage, StageV1::Closed);
    assert_eq!(
        (
            p.b.totals.realized,
            p.b.totals.recovered,
            p.b.totals.retired
        ),
        (600, 600, 800)
    );
    assert_eq!(
        p.step(7, 157, ActionV1::Recover { loss, amount: 1 }),
        Err(R::Closed)
    );
    assert_eq!(p.step(6, 158, ActionV1::PayFee), Err(R::Closed));
}

#[test]
fn i02_dispute_is_scoped_and_external_pending_cannot_be_released_or_refunded() {
    let mut p = Pilot::new(sample_mandate());
    p.start();
    p.step(9, 30, ActionV1::Inspect(proof(10, false))).unwrap();
    p.step(
        6,
        30,
        ActionV1::Dispute {
            claim: [10; 32],
            objection: [8; 32],
        },
    )
    .unwrap();
    p.step(
        2,
        31,
        ActionV1::Reconcile {
            claim: [10; 32],
            status: FinalityV1::Pending,
            evidence: [9; 32],
        },
    )
    .unwrap();
    let status = p.loan.status(p.original.facility, 31).unwrap();
    assert_eq!(status.unresolved_external_claims, 0);
    assert_eq!(
        (status.pending_settlements, status.contested_claims),
        (1, 1)
    );
    assert_eq!(p.step(1, 31, ActionV1::Release([10; 32])), Err(R::Conflict));
    p.prove(11, 40);
    p.step(1, 40, ActionV1::Release([11; 32])).unwrap();
    assert_eq!(
        p.step(1, 41, ActionV1::Resolve(proof(10, true))),
        Err(R::Unauthorized)
    );
    p.step(4, 42, ActionV1::Resolve(proof(10, false))).unwrap();
    let status = p.loan.status(p.original.facility, 42).unwrap();
    assert_eq!(
        (status.pending_settlements, status.contested_claims),
        (1, 0)
    );
    assert_eq!(status.covered_settlements, 1);
    assert_eq!(p.step(6, 51, ActionV1::Expire), Err(R::Pending));
    p.step(
        2,
        52,
        ActionV1::Reconcile {
            claim: [10; 32],
            status: FinalityV1::Expired,
            evidence: [10; 32],
        },
    )
    .unwrap();
    p.step(6, 53, ActionV1::Expire).unwrap();
    p.step(7, 54, ActionV1::Repay(300)).unwrap();
    let status = p.loan.status(p.original.facility, 54).unwrap();
    assert_eq!(status.stage, StageV1::Closed);
    assert_eq!(
        (status.pending_settlements, status.expired_settlements),
        (0, 1)
    );
    assert_eq!(status.covered_settlements, 1);
    assert_eq!(
        (p.b.totals.custody, p.b.totals.fees, p.supplier),
        (0, 0, 700)
    );
}

#[test]
fn i17_cutover_preserves_refund_only_once() {
    let mut p = Pilot::new(productive());
    p.select();
    p.step(1, 20, ActionV1::Reserve).unwrap();
    p.step(6, 22, ActionV1::Deposit).unwrap();
    p.b.action = EconomicActionV1::Terminate;
    assert_eq!(p.step(7, 25, ActionV1::Deposit), Err(R::Closed));
    assert_eq!(
        p.step(9, 25, ActionV1::Expire).unwrap(),
        vec![Cash::Refund(actor(6), 200), Cash::Refund(actor(11), 200)]
    );
    assert_eq!(p.b.totals, TotalsV1::default());
    assert!(p.step(9, 26, ActionV1::Expire).is_err());
}

#[test]
fn g01_a_productive_subscription_requires_fresh_guidance_but_a_quote_does_not() {
    let m = productive();
    let x = observation(&m);
    let mut expired = x;
    expired.expires_at = 19;
    let mut disputed = x;
    disputed.disputed = true;
    let mut shallow = x;
    shallow.depth = 0;
    let mut paused = x;
    paused.gap_bp = -1000;
    for (close, refusal) in [
        (None, R::Evidence),
        (Some(expired), R::Expired),
        (Some(disputed), R::Conflict),
        (Some(shallow), R::Capacity),
        (Some(paused), R::Limit),
    ] {
        let mut p = Pilot::new(m.clone());
        p.b = Book::new(&m).unwrap();
        if let Some(close) = close {
            p.b.observe(close, 10).unwrap();
        }
        p.approve_with(p.quote());
        let before = p.clone();
        assert_eq!(p.step(11, 19, ActionV1::Subscribe), Err(refusal));
        assert_eq!(p, before);
        let mut corrected = x;
        corrected.version = 2;
        corrected.expires_at = 190;
        p.b.observe(corrected, 20).unwrap();
        assert_eq!(p.b.guidance_period(110), Err(R::Stale));
        assert_eq!(
            p.step(11, 20, ActionV1::Subscribe).unwrap(),
            vec![Cash::Lock(200)]
        );
        assert_eq!((p.b.totals.reserved_issue, p.b.totals.undrawn), (0, 0));
        p.step(1, 21, ActionV1::Reserve).unwrap();
        assert_eq!((p.b.totals.reserved_issue, p.b.totals.undrawn), (800, 800));
    }

    let mut funded = Pilot::new(sample_mandate());
    funded.select();
    assert_eq!(funded.b.totals.custody, 1000);
    assert!(funded.b.exposure().guidance.is_none());
}

#[test]
fn g02_a_disputed_close_preserves_reserved_draws_appeals_and_servicing() {
    let m = productive();
    let mut p = Pilot::new(m.clone());
    p.select();
    p.step(1, 20, ActionV1::Reserve).unwrap();
    let mut x = observation(&m);
    x.version = 2;
    x.disputed = true;
    p.b.observe(x, 21).unwrap();
    p.step(6, 21, ActionV1::Deposit).unwrap();
    p.step(7, 22, ActionV1::Deposit).unwrap();
    p.step(1, 23, ActionV1::Start).unwrap();
    p.prove(10, 30);
    p.step(
        7,
        30,
        ActionV1::Dispute {
            claim: [10; 32],
            objection: [1; 32],
        },
    )
    .unwrap();
    assert_eq!(p.step(1, 30, ActionV1::Release([10; 32])), Err(R::Conflict));
    p.step(4, 31, ActionV1::Resolve(proof(10, true))).unwrap();
    p.step(1, 32, ActionV1::Release([10; 32])).unwrap();
    p.prove(11, 40);
    p.step(1, 40, ActionV1::Release([11; 32])).unwrap();
    p.step(7, 60, ActionV1::Repay(800)).unwrap();
    p.step(7, 61, ActionV1::PayFee).unwrap();
    assert_eq!(p.loan.stage, StageV1::Closed);
    assert_eq!((p.b.totals.issued, p.b.totals.retired), (800, 800));
    assert_eq!((p.b.totals.custody, p.b.pending_fees), (0, 0));
}

#[test]
fn g01_dispute_and_stale_observations_stop_new_work_only() {
    let m = productive();
    let mut p = Pilot::new(m.clone());
    p.select();
    let mut x = observation(&m);
    assert_eq!(p.b.observe(x, 19), Err(R::Stale));
    x.version = 2;
    x.disputed = true;
    p.b.observe(x, 19).unwrap();
    let before = p.clone();
    assert_eq!(p.step(1, 20, ActionV1::Reserve), Err(R::Conflict));
    assert_eq!(p, before);
    p.step(6, 30, ActionV1::Expire).unwrap();
    assert_eq!(p.b.totals.custody, 0);
}

#[test]
fn g01_a_correction_that_cannot_be_assessed_closes_the_earlier_approval() {
    let m = productive();
    let mut p = Pilot::new(m.clone());
    p.select();
    let approved = p.b.exposure().guidance.unwrap();
    assert!(approved.budget > 0 && approved.reserves.is_some());
    let mut x = observation(&m);
    x.version = 2;
    // More is earmarked than the certified cash. The figures fail assessment,
    // but the publisher has already withdrawn the earlier close.
    x.capital.earmarks = x.capital.cash + 1;
    p.b.observe(x, 19).unwrap();
    let closed = p.b.exposure().guidance.unwrap();
    assert_eq!((closed.version, closed.budget), (2, 0));
    assert_eq!(closed.reserves, None);
    let before = p.clone();
    assert_eq!(p.step(1, 20, ActionV1::Reserve), Err(R::InvalidTerms));
    assert_eq!(p, before);
    // A corrected version opens the same period again.
    let mut fixed = observation(&m);
    fixed.version = 3;
    p.b.observe(fixed, 20).unwrap();
    p.step(1, 20, ActionV1::Reserve).unwrap();
}

#[test]
fn i16_a_producer_cannot_split_live_exposure_by_relabelling_its_group() {
    let m = sample_mandate();
    let mut book = Book::new(&m).unwrap();
    let first = order(&m);
    let mut next = order(&m);
    next.order = filed(&m, 102);
    next.title = [112; 32];
    next.schedule[0].id = [12; 32];
    next.schedule[1].id = [13; 32];
    // Both reservations fit the outstanding and loss ceilings together.
    // The 1,000 group cap is the only limit that rules out 800 + 800.
    book.reserve(&m, &first, 500, 20).unwrap();
    let before = book.clone();
    assert_eq!(book.reserve(&m, &next, 500, 20), Err(R::Limit));
    assert_eq!(book, before);
    next.cluster = [113; 32];
    next.groups[0] = next.cluster;
    next.validate(&m).unwrap();
    assert_eq!(book.reserve(&m, &next, 500, 20), Err(R::Limit));
    assert_eq!(book, before);
    // A second producer in an independent group can use the remaining room.
    next.producer = actor(21);
    next.order = order_id(m.facility, digest(&next.producer).unwrap(), [102; 16]);
    let mut affiliate = next.clone();
    affiliate.cluster = first.cluster;
    affiliate.groups[0] = first.cluster;
    assert_eq!(book.reserve(&m, &affiliate, 500, 20), Err(R::Limit));
    assert_eq!(book, before);
    book.reserve(&m, &next, 500, 20).unwrap();
    assert_eq!(book.totals.undrawn, 1_600);
    assert_eq!(book.totals.at_risk, 600);
}

#[test]
fn i16_group_binding_survives_partial_discharge_and_ends_at_zero() {
    let mut m = sample_mandate();
    m.limits.cluster = 1_600;
    let mut book = Book::new(&m).unwrap();
    let first = order(&m);
    let mut next = first.clone();
    next.order = filed(&m, 102);
    next.title = [112; 32];
    next.schedule[0].id = [12; 32];
    next.schedule[1].id = [13; 32];
    book.reserve(&m, &first, 500, 20).unwrap();
    book.reserve(&m, &next, 500, 20).unwrap();
    assert_eq!(book.producers[&first.producer], (first.cluster, 1_600));
    let mut relabelled = first.clone();
    relabelled.cluster = [113; 32];
    relabelled.groups[0] = relabelled.cluster;
    for (order, prior, amount) in [(&first, 800, 800), (&next, 800, 799), (&next, 1, 1)] {
        // The same gate precedes application and provider subscription.
        for stake in [None, Some(500)] {
            assert_eq!(book.check_award(&relabelled, 20, stake), Err(R::Limit));
        }
        book.discharge(order, prior, amount, 0, 500).unwrap();
        book.totals.undrawn -= amount;
        book.validate().unwrap();
    }
    assert!(book.producers.is_empty() && book.clusters.is_empty());
    book.check_award(&relabelled, 20, None).unwrap();
    book.reserve(&m, &relabelled, 500, 20).unwrap();
    let before = book.clone();
    book.producers.get_mut(&first.producer).unwrap().1 -= 1;
    assert_eq!(book.validate(), Err(R::Evidence));
    let mut invalid = before.clone();
    invalid.producers.insert(actor(42), (first.cluster, 0));
    assert_eq!(invalid.validate(), Err(R::Evidence));
    let mut invalid = before;
    assert_eq!(invalid.discharge(&first, 800, 1, 0, 500), Err(R::Evidence));
}

#[test]
fn i16_restore_rebuilds_producers_even_when_control_group_totals_match() {
    let mut p = Pilot::new(sample_mandate());
    p.select();
    p.step(1, 20, ActionV1::Reserve).unwrap();
    p.b.live = 1;
    let mut rebuilt = restore::Reconciliation::default();
    rebuilt.include(&p.loan, &p.original).unwrap();
    rebuilt.check(&p.b).unwrap();
    let exposure = p.b.producers.remove(&p.loan.c.producer).unwrap();
    p.b.producers.insert(actor(42), exposure);
    p.b.validate().unwrap();
    assert_eq!(rebuilt.check(&p.b), Err(R::Evidence));
    let mut other = p.loan.clone();
    other.c.cluster = [113; 32];
    other.c.groups[0] = other.c.cluster;
    assert_eq!(rebuilt.include(&other, &p.original), Err(R::Evidence));
}

#[test]
fn i16_only_one_last_loss_reservation_in_either_order() {
    for ids in [[21, 22], [22, 21]] {
        let mut m = sample_mandate();
        m.limits.loss = 5_000;
        let mut b = Book::new(&m).unwrap();
        b.totals.realized = 4_800;
        let mut c = order(&m);
        c.order = filed(&m, ids[0]);
        let before = b.clone();
        for request in [201, 300] {
            assert_eq!(b.reserve(&m, &c, 800 - request, 20), Err(R::Limit));
            assert_eq!(b, before);
        }
        b.clone().reserve(&m, &c, 600, 20).unwrap();
        b.reserve(&m, &c, 650, 20).unwrap();
        let first = b.clone();
        c.producer = actor(21);
        c.order = order_id(m.facility, digest(&c.producer).unwrap(), [ids[1]; 16]);
        c.cluster = [ids[1]; 32];
        c.groups[0] = c.cluster;
        assert_eq!(b.reserve(&m, &c, 650, 20), Err(R::Limit));
        assert_eq!(b, first);
        assert_eq!(b.totals.at_risk, 150);
    }
}

fn change(m: &MandateV1, action: EconomicActionV1, height: u64) -> (MandateV1, AuthorizationV1) {
    let mut next = m.clone();
    next.sequence += 1;
    next.predecessor = Some(m.id().unwrap());
    if action == EconomicActionV1::Transfer {
        next.manager = actor(33);
    }
    let auth = AuthorizationV1 {
        root: m.root,
        facility: m.facility,
        sequence: next.sequence,
        predecessor: next.predecessor,
        mandate: next.id().unwrap(),
        action,
        attempt: iroha_data_model::governance::types::GovernanceAttemptId::new([14; 32]),
        certificate: [88; 32],
        activated_at: height,
    };
    (next, auth)
}

#[test]
fn i17_custodian_can_record_overdue_debt_after_operator_exit_without_inheriting_power() {
    for m in [sample_mandate(), productive()] {
        let mut p = Pilot::new(m);
        p.release_all();
        let file = ActionV1::Workout([99; 32]);
        let totals = p.b.totals.clone();
        let mut expired = p.clone();
        let end = expired.original.expires;
        assert_eq!(expired.step(2, end, file.clone()), Err(R::Unauthorized));
        assert!(expired.step(2, end + 1, file.clone()).unwrap().is_empty());
        assert_eq!(expired.b.totals, totals);

        let (paused, pause) = change(&p.original, EconomicActionV1::Suspend, 60);
        p.b.successor(&pause, &paused).unwrap();
        assert_eq!(p.step(2, 151, file.clone()), Err(R::Unauthorized));
        let (stopped, stop) = change(&paused, EconomicActionV1::Terminate, 152);
        p.b.successor(&stop, &stopped).unwrap();
        let (mut next, mut transfer) = change(&stopped, EconomicActionV1::Transfer, 153);
        next.custodian = actor(34);
        next.auditor = actor(35);
        transfer.mandate = next.id().unwrap();
        p.b.successor(&transfer, &next).unwrap();
        for who in [33, 34, 3, 7] {
            assert_eq!(p.step(who, 154, file.clone()), Err(R::Unauthorized));
        }
        assert_eq!(p.step(2, 154, ActionV1::Workout([0; 32])), Err(R::Evidence));
        assert!(p.step(2, 154, file.clone()).unwrap().is_empty());
        assert_eq!(p.loan.stage, StageV1::Workout);
        assert_eq!(p.b.totals, totals);
        assert_eq!(p.step(2, 155, file), Err(R::Closed));
        let write_off = ActionV1::WriteOff(RecoveryV1 {
            valuation: [27; 32],
            outstanding: 800,
            protected: 200,
        });
        for who in [2, 35] {
            assert_eq!(p.step(who, 155, write_off.clone()), Err(R::Unauthorized));
        }
        p.step(3, 155, write_off).unwrap();
        assert_eq!(p.b.totals.realized, 600);
        assert_eq!(p.loan.stage, StageV1::Impaired);
        let loss = p.history.last().unwrap().2.operation;
        p.step(7, 156, ActionV1::Recover { loss, amount: 600 })
            .unwrap();
        assert_eq!(p.loan.stage, StageV1::Closed);
        assert_eq!(p.b.totals.recovered, 600);
        assert_eq!(p.b.totals.issued, p.b.totals.retired);
    }
}

#[test]
fn i17_transfer_does_not_revive_the_predecessors_issuance() {
    let mut p = Pilot::new(productive());
    p.start();
    p.prove(10, 30);
    let (stopped, stop) = change(&p.original, EconomicActionV1::Terminate, 31);
    p.b.successor(&stop, &stopped).unwrap();
    let (next, transfer) = change(&stopped, EconomicActionV1::Transfer, 32);
    p.b.successor(&transfer, &next).unwrap();
    assert_eq!(p.step(1, 33, ActionV1::Release([10; 32])), Err(R::Closed));
    assert!(p.step(33, 33, ActionV1::Release([10; 32])).is_err());
    p.step(7, 34, ActionV1::Expire).unwrap();
    assert_eq!(p.b.totals.issued, 0);
    assert_eq!(p.b.totals.custody, 0);
    assert!(p.step(7, 35, ActionV1::Expire).is_err());
}

#[test]
fn i18_ordered_replay_rechecks_every_leg_and_rejects_a_changed_receipt() {
    let world = crate::state::World::default();
    let view = world.view();
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(
            sample_mandate().root,
        )),
    );
    let mut maximum = sample_mandate();
    maximum.limits.fee = u64::MAX;
    for m in [sample_mandate(), productive(), maximum] {
        let mut p = Pilot::boats(m.clone());
        p.release_all();
        p.step(7, 60, ActionV1::Repay(800)).unwrap();
        p.step(7, 61, ActionV1::PayFee).unwrap();
        let active = m.id().unwrap();
        let mut stream = Vec::new();
        let op = |id, business, action| OperationV1 {
            operation: [id; 32],
            facility: m.facility,
            mandate: active,
            business,
            prior: 0,
            action,
        };
        stream.push((
            m.manager.clone(),
            10,
            op(200, m.facility, ActionV1::FundAdministration),
            vec![Cash::Lock(180)],
        ));
        if m.path.is_some() {
            let mut observe = op(201, m.facility, ActionV1::Observe(observation(&m)));
            observe.prior = 1;
            stream.push((m.publisher.clone(), 10, observe, vec![]));
        }
        stream.push((
            actor(6),
            11,
            op(202, p.loan.c.order, ActionV1::Apply(p.loan.c.clone())),
            vec![],
        ));
        for (signer, h, mut step, cash) in p.history {
            step.prior += 1;
            stream.push((signer, h, step, cash));
        }
        let mut replay = journal::Replay::new(&m, 9).unwrap();
        let mut b = Book::new(&m).unwrap();
        let mut loan = None;
        for (signer, h, request, cash) in stream {
            let applied = apply_entry(
                &mut b,
                &m,
                &signer,
                &request,
                loan.take(),
                h,
                journal::CivicStep::default(),
            )
            .unwrap();
            loan = applied.order;
            assert_eq!(applied.cash, cash);
            let entry = Entry {
                observation: None,
                active,
                signer,
                request,
                cash,
            };
            let entry: Entry = read_frame(&frame(&entry).unwrap()).unwrap();
            let mut altered = applied.receipt.clone();
            altered.totals.fees ^= 1;
            assert_eq!(
                replay.verify(&view, &network, &m, &entry, &altered),
                Err(R::Evidence)
            );
            let mut misdirected = entry.clone();
            misdirected.cash.push(Cash::Pay(actor(44), 1));
            assert_eq!(
                replay.verify(&view, &network, &m, &misdirected, &applied.receipt),
                Err(R::Evidence)
            );
            replay
                .verify(&view, &network, &m, &entry, &applied.receipt)
                .unwrap();
            assert_eq!(replay.book, b);
            let mut check = restore::Reconciliation::default();
            if let Some(order) = &loan {
                assert_eq!(replay.loans.get(&order.c.order), Some(order));
                check.include(order, &m).unwrap();
            }
            check.check(&b).unwrap();
            let mut wrong = b.clone();
            wrong.totals.fees ^= 1;
            assert_eq!(check.check(&wrong), Err(R::Evidence));
            let mut wrong = b.clone();
            wrong.pending_fees ^= 1;
            assert_eq!(check.check(&wrong), Err(R::Evidence));
        }
        assert_eq!(b.totals.fees, m.limits.fee);
        assert_eq!(b.pending_fees, 0);
        assert_eq!(b.live, 0);
        let (stopped, stop) = change(&m, EconomicActionV1::Terminate, 62);
        replay.advance(&stopped, &stop).unwrap();
        assert!(replay.advance(&stopped, &stop).is_err());
        assert_eq!(replay.book.extinguished_through, 2);
    }
}

#[test]
fn i02_compensation_requires_prior_uncertainty_and_an_independent_finding() {
    let mut p = Pilot::new(sample_mandate());
    p.start();
    let notice = |status, t| ActionV1::Reconcile {
        claim: [10; 32],
        status,
        evidence: [t; 32],
    };
    assert_eq!(
        p.step(2, 30, notice(FinalityV1::Expired, 5)),
        Err(R::Pending)
    );
    assert_eq!(
        p.step(4, 30, notice(FinalityV1::Compensated, 6)),
        Err(R::Pending)
    );
    p.step(2, 30, notice(FinalityV1::Pending, 7)).unwrap();
    assert_eq!(
        p.step(2, 31, notice(FinalityV1::Pending, 8)),
        Err(R::Duplicate)
    );
    assert_eq!(
        p.step(2, 32, notice(FinalityV1::Compensated, 9)),
        Err(R::Unauthorized)
    );
    assert_eq!(
        p.step(4, 32, notice(FinalityV1::Compensated, 7)),
        Err(R::Evidence)
    );
    p.step(4, 33, notice(FinalityV1::Compensated, 10)).unwrap();
    assert_eq!(
        p.step(2, 34, notice(FinalityV1::Covered, 11)),
        Err(R::Closed)
    );
    assert_eq!(p.step(1, 35, ActionV1::Release([10; 32])), Err(R::Evidence));
    p.step(6, 81, ActionV1::Expire).unwrap();
    let status = p.loan.status(p.original.facility, 81).unwrap();
    assert_eq!(status.stage, StageV1::Closed);
    assert_eq!(
        (status.pending_settlements, status.compensated_settlements),
        (0, 1)
    );
    assert_eq!(p.b.totals.custody, 0);
    assert_eq!(p.b.totals.returned, 0);
    assert_eq!(p.b.totals.released, 0);
    assert_eq!(p.supplier, 400);
}

#[test]
fn i17_only_assenting_parties_retain_account_bindings_until_discharge() {
    let mut pilot = Pilot::new(sample_mandate());
    assert_eq!(
        pilot.loan.parties(&pilot.original),
        std::collections::BTreeSet::from([actor(6)])
    );
    pilot.release_all();
    let bound = pilot.loan.parties(&pilot.original);
    for id in [1, 2, 3, 4, 5, 6, 7, 8, 9, 11] {
        assert!(bound.contains(&actor(id)));
    }
    assert!(!bound.contains(&actor(12)));
    pilot.step(7, 60, ActionV1::Repay(800)).unwrap();
    assert!(!pilot.loan.parties(&pilot.original).is_empty());
    pilot.step(6, 61, ActionV1::PayFee).unwrap();
    assert!(pilot.loan.parties(&pilot.original).is_empty());
}

#[test]
fn i18_arrears_use_the_committed_height_and_remaining_principal() {
    let mut p = Pilot::new(sample_mandate());
    p.release_all();
    let id = p.original.facility;
    assert_eq!(p.loan.status(id, 150).unwrap().arrears, 0);
    assert_eq!(p.loan.status(id, 151).unwrap().arrears, 800);
    p.step(7, 152, ActionV1::Repay(555)).unwrap();
    let status = p.loan.status(id, 152).unwrap();
    assert_eq!(status.arrears, 245);
    assert_eq!(status.stage, StageV1::Current);
    p.step(1, 153, ActionV1::Workout([77; 32])).unwrap();
    assert_eq!(p.loan.status(id, 153).unwrap().arrears, 245);
    p.step(7, 154, ActionV1::Repay(245)).unwrap();
    assert_eq!(p.loan.status(id, 154).unwrap().arrears, 0);
    assert_eq!(p.loan.status(id, 154).unwrap().fees_paid, 0);
}

fn gauges() -> Pilot {
    let mut m = productive();
    m.limits.outstanding = 3600;
    m.limits.cluster = 3600;
    m.limits.period_issue = 3240;
    m.limits.gross_issue = 3240;
    m.limits.loss = 3240;
    m.limits.fee = 108;
    let path = m.path.as_mut().unwrap();
    path.target = 16960;
    path.cap_bp = 32400;
    let mut p = Pilot::new(m);
    p.loan.c.principal = 3600;
    p.loan.c.schedule[0].amount = 2000;
    p.loan.c.schedule[0].junior = 200;
    p.loan.c.schedule[1].amount = 1600;
    p.loan.c.schedule[1].junior = 160;
    p.loan.c.own = 0;
    p.loan.c.deposits.clear();
    let mut quote = p.quote();
    quote.fee = 108;
    quote.protection = 0;
    p.select_with(quote);
    assert_eq!(p.b.totals.custody, 360);
    assert_eq!(p.step(11, 19, ActionV1::Subscribe), Err(R::Duplicate));
    p.step(1, 20, ActionV1::Reserve).unwrap();
    let t = p.b.totals;
    assert_eq!(
        (t.at_risk, t.reserved_issue, t.undrawn, t.junior_undrawn),
        (3240, 3240, 3600, 360)
    );
    p.step(1, 21, ActionV1::Start).unwrap();
    p
}

#[test]
fn i10_funded_junior_capital_is_spent_once_and_returns_after_issued_principal() {
    let mut p = gauges();
    p.prove(10, 30);
    p.step(1, 30, ActionV1::Release([10; 32])).unwrap();
    assert_eq!((p.b.totals.issued, p.b.totals.custody), (1800, 160));
    let released = p.loan.status(p.original.facility, 30).unwrap();
    assert_eq!(
        (
            released.protection,
            released.junior_open,
            released.junior_undrawn
        ),
        (0, 200, 160)
    );
    assert_eq!(p.step(7, 31, ActionV1::Repay(1801)), Err(R::Pending));
    p.prove(11, 40);
    p.step(1, 40, ActionV1::Release([11; 32])).unwrap();
    assert_eq!(p.supplier, 3600);
    assert_eq!((p.b.totals.issued, p.b.totals.custody), (3240, 0));
    let mut failed = p.clone();
    assert_eq!(
        p.step(7, 140, ActionV1::Repay(3600)).unwrap(),
        vec![
            Cash::Lock(3600),
            Cash::Retire(3240),
            Cash::Pay(actor(11), 360)
        ]
    );
    p.step(6, 141, ActionV1::PayFee).unwrap();
    let t = p.b.totals;
    assert_eq!(
        (
            t.retired,
            t.returned + t.fees,
            5000 - t.retired - t.returned - t.fees
        ),
        (3240, 468, 1292)
    );
    failed.step(7, 140, ActionV1::Repay(3000)).unwrap();
    failed.step(1, 151, ActionV1::Workout([70; 32])).unwrap();
    failed
        .step(
            3,
            152,
            ActionV1::WriteOff(RecoveryV1 {
                outstanding: 600,
                protected: 0,
                valuation: [71; 32],
            }),
        )
        .unwrap();
    let loss = [failed.number; 32];
    let t = failed.b.totals;
    assert_eq!(
        (
            t.issued - t.retired,
            t.junior_lost,
            t.realized,
            t.fees,
            t.returned
        ),
        (240, 360, 240, 0, 0)
    );
    assert_eq!(failed.step(6, 153, ActionV1::PayFee), Err(R::Closed));
    assert_eq!(
        failed
            .step(7, 154, ActionV1::Recover { loss, amount: 300 })
            .unwrap(),
        vec![Cash::Lock(300), Cash::Retire(240), Cash::Pay(actor(11), 60)]
    );
    failed
        .step(7, 155, ActionV1::Recover { loss, amount: 300 })
        .unwrap();
    let t = failed.b.totals;
    let recovered = failed.loan.status(failed.original.facility, 155).unwrap();
    assert_eq!(
        (
            recovered.junior_open,
            recovered.junior_lost,
            recovered.junior_recovered
        ),
        (0, 360, 360)
    );
    assert_eq!(
        (t.recovered, t.junior_recovered, t.realized, t.junior_lost),
        (240, 360, 240, 360)
    );
    assert_eq!(failed.loan.stage, StageV1::Closed);
    for ended in [p, failed] {
        let mut check = restore::Reconciliation::default();
        check.include(&ended.loan, &ended.original).unwrap();
        check.check(&ended.b).unwrap();
    }
}

#[test]
fn i10_unused_subordinated_cash_returns_without_restoring_issued_supply() {
    let mut p = gauges();
    p.prove(10, 30);
    p.step(1, 30, ActionV1::Release([10; 32])).unwrap();
    assert_eq!(
        p.step(6, 81, ActionV1::Expire).unwrap(),
        vec![Cash::Refund(actor(11), 160)]
    );
    assert_eq!(p.step(6, 82, ActionV1::Expire), Err(R::Closed));
    let t = p.b.totals;
    assert_eq!(
        (
            t.outstanding,
            t.at_risk,
            t.issued,
            t.reserved_issue,
            t.junior_undrawn,
            t.junior_released
        ),
        (2000, 1800, 1800, 0, 0, 200)
    );
    p.step(7, 85, ActionV1::Repay(2000)).unwrap();
    assert_eq!(p.loan.stage, StageV1::Closed);
    assert_eq!(p.b.totals.fees, 0);
}

#[test]
fn g02_only_realized_issuance_enters_carry_even_without_an_expiry_call() {
    for released in [false, true] {
        let mut m = productive();
        m.limits.gross_issue = 2000;
        m.limits.loss = 2000;
        m.limits.cluster = 2000;
        let mut p = Pilot::new(m.clone());
        if released {
            p.release_all();
        } else {
            p.start();
        }
        let mut x = observation(&m);
        x.version = 2;
        x.disputed = true;
        p.b.observe(x, 45).unwrap();
        let disputed = p.b.exposure().guidance.unwrap();
        assert!(disputed.disputed);
        assert_eq!((disputed.budget, disputed.version), (0, 2));
        // No further admission on a disputed close. The next quarter restores a
        // 1,000 budget, of which any 800 actually minted must be paid down first.
        x.quarter = 1;
        x.available_at = 110;
        x.expires_at = 190;
        x.disputed = false;
        p.b.observe(x, 110).unwrap();
        let next_close = p.b.exposure().guidance.unwrap();
        assert_eq!(next_close.carry, if released { 800 } else { 0 });
        assert_eq!((next_close.quarter, next_close.expires_at), (1, 190));
        let mut next = order(&m);
        next.order = filed(&m, 177);
        next.title = [178; 32];
        next.quote_until += 100;
        next.title_until += 100;
        next.due += 100;
        for row in &mut next.schedule {
            row.id[0] += 100;
            row.earliest += 100;
            row.deadline += 100;
        }
        let before = p.b.clone();
        let result = p.b.reserve(&m, &next, 200, 120);
        if released {
            assert_eq!(result, Err(R::Limit));
            assert_eq!(before, p.b);
        } else {
            result.unwrap();
            assert_eq!(p.b.totals.reserved_issue, 1600);
        }
    }
}

#[test]
fn i17_any_keeper_can_return_sixteen_only_to_the_original_owner() {
    let mut m = productive();
    m.limits.loss = 800;
    let mut p = Pilot::new(m.clone());
    let mut c = order(&m);
    c.own = 16;
    c.deposits.clear();
    p.loan = Loan::open(c, &m, &actor(6), 10).unwrap();
    p.select_with(QuoteV1 {
        protection: 0,
        ..p.quote()
    });
    assert!(p.history.last().unwrap().3.is_empty());
    p.step(1, 20, ActionV1::Reserve).unwrap();
    p.step(6, 21, ActionV1::Deposit).unwrap();
    let (stopped, stop) = change(&m, EconomicActionV1::Terminate, 22);
    p.b.successor(&stop, &stopped).unwrap();
    assert_eq!(p.step(1, 23, ActionV1::Start), Err(R::Closed));
    assert_eq!(
        p.step(55, 24, ActionV1::Expire).unwrap(),
        vec![Cash::Refund(actor(6), 16)]
    );
    assert_eq!(p.b.totals, TotalsV1::default());
    assert_eq!(p.step(56, 25, ActionV1::Expire), Err(R::Closed));
}

#[test]
fn zero_existing_funds_create_no_asset_movements() {
    let mut m = productive();
    m.limits.loss = 800;
    let mut p = Pilot::new(m.clone());
    let mut c = order(&m);
    c.own = 0;
    c.deposits.clear();
    p.loan = Loan::open(c, &m, &actor(6), 10).unwrap();
    p.select_with(QuoteV1 {
        protection: 0,
        ..p.quote()
    });
    assert!(p.history.last().unwrap().3.is_empty());
    let mut expiry = p.clone();
    assert!(expiry.step(55, 30, ActionV1::Expire).unwrap().is_empty());
    p.step(1, 20, ActionV1::Reserve).unwrap();
    assert!(p.step(1, 21, ActionV1::Start).unwrap().is_empty());
    assert_eq!(p.supplier, 0);
}

mod civic_replay;
#[path = "loan_tests.rs"]
mod loan_tests;

fn import_terms(m: &MandateV1, c: &CommitmentV1, index: usize) -> guidance::SettlementTermsV1 {
    guidance::SettlementTermsV1 {
        mandate: c.mandate,
        order: c.order,
        claim: c.schedule[index].id,
        deadline: c.schedule[index].deadline,
        reviewer: digest(&m.appeal).unwrap(),
        review_at: c.review_at().unwrap(),
        currency: [60; 32],
        custodian: digest(&m.custodian).unwrap(),
        inspector: digest(&c.inspector).unwrap(),
        local: digest(&c.buyer).unwrap(),
        common: digest(&m.auditor).unwrap(),
        foreign: Some(digest(&actor(26)).unwrap()),
        residual_risk: guidance::SettlementRiskV1::Foreign,
        kind: guidance::SettlementKindV1::Import {
            invoice: 8000,
            substitution: 1000,
            local_due: 12000,
            local_currency: [61; 32],
        },
    }
}

fn dock_order() -> Pilot {
    let m = sample_mandate();
    let mut p = Pilot::new(m.clone());
    let mut c = order(&m);
    c.schedule[0].settlement = Some(import_terms(&m, &c, 0));
    for party in [
        m.appeal.clone(),
        m.manager.clone(),
        c.producer.clone(),
        c.providers[0].clone(),
    ] {
        let mut tainted = c.clone();
        tainted.schedule[0].settlement.as_mut().unwrap().foreign = Some(digest(&party).unwrap());
        assert_eq!(tainted.validate(&m), Err(R::Conflict));
    }
    let mut substituted = c.clone();
    substituted.schedule[0].settlement.as_mut().unwrap().common = digest(&actor(29)).unwrap();
    assert_eq!(substituted.validate(&m), Err(R::Evidence));
    let first = c.schedule[0];
    for (claim, deadline) in [([99; 32], first.deadline), (first.id, first.deadline - 1)] {
        let mut substituted = c.clone();
        let terms = substituted.schedule[0].settlement.as_mut().unwrap();
        (terms.claim, terms.deadline) = (claim, deadline);
        assert_eq!(substituted.validate(&m), Err(R::Evidence));
    }
    p.loan = Loan::open(c, &m, &actor(6), 10).unwrap();
    p.select();
    p.step(1, 20, ActionV1::Reserve).unwrap();
    p.step(6, 21, ActionV1::Deposit).unwrap();
    p.step(7, 22, ActionV1::Deposit).unwrap();
    p
}

fn outside(id: u8, change: guidance::SettlementChangeV1) -> ActionV1 {
    ActionV1::Settlement {
        claim: [10; 32],
        action: guidance::SettlementActionV1 {
            evidence: [id; 32],
            available_at: if matches!(change, guidance::SettlementChangeV1::Cancel) {
                51
            } else {
                22
            },
            expires_at: 100,
            change,
        },
    }
}

fn pledge(id: u8, unit: u8, amount: u64) -> guidance::SettlementChangeV1 {
    guidance::SettlementChangeV1::Pledge {
        title: [id; 32],
        owner: [id + 1; 32],
        currency: [unit; 32],
        amount,
        source: guidance::SettlementSourceV1::Final,
    }
}

#[test]
fn i13_three_consents_and_separate_coverage_before_the_first_irreversible_transfer() {
    use guidance::SettlementChangeV1::*;
    let mut p = dock_order();
    let contract = p.loan.c.schedule[0].settlement.unwrap();
    let consent = contract.consent().unwrap();
    assert_eq!(p.step(1, 23, ActionV1::Start), Err(R::Pending));
    assert!(p.step(1, 23, outside(40, consent)).is_err());
    p.step(7, 23, outside(40, consent)).unwrap();
    assert!(p.step(2, 23, outside(41, pledge(70, 60, 6400))).is_err());
    p.step(3, 23, outside(42, consent)).unwrap();
    let mut altered = contract;
    altered.residual_risk = guidance::SettlementRiskV1::Local;
    let before = p.clone();
    assert_eq!(
        p.step(2, 23, outside(43, pledge(70, 60, 6400))),
        Err(R::Pending)
    );
    assert_eq!(
        p.step(26, 23, outside(49, altered.consent().unwrap())),
        Err(R::Evidence)
    );
    assert_eq!(p.step(27, 23, outside(49, consent)), Err(R::Unauthorized));
    assert_eq!(p, before);
    let observed = p.loan.status(p.original.facility, 23).unwrap().external[0].unwrap();
    assert_eq!(observed.foreign_consent, Some(false));
    assert!(!observed.accepted());
    assert!(!p.loan.parties(&p.original).contains(&actor(26)));
    p.step(26, 23, outside(49, consent)).unwrap();
    assert!(p.loan.parties(&p.original).contains(&actor(26)));
    assert_eq!(p.step(26, 23, outside(50, consent)), Err(R::Duplicate));
    p.step(2, 23, outside(43, pledge(70, 60, 6400))).unwrap();
    p.step(2, 23, outside(44, pledge(72, 61, 12000))).unwrap();
    let before = p.clone();
    assert!(p.step(2, 24, outside(45, pledge(70, 60, 400))).is_err());
    assert!(p.step(2, 24, outside(46, Finalize)).is_err());
    assert_eq!(p.step(1, 24, ActionV1::Start), Err(R::Pending));
    assert_eq!(p, before);
    p.step(2, 24, outside(47, pledge(74, 60, 600))).unwrap();
    p.step(2, 24, outside(48, Finalize)).unwrap();
    assert_eq!(
        p.loan
            .status(p.original.facility, 24)
            .unwrap()
            .unresolved_external_claims,
        1
    );
    assert_eq!(
        p.step(1, 25, ActionV1::Start).unwrap(),
        vec![Cash::Pay(actor(8), 400)]
    );
    let mut disputed = p.clone();
    let dispute = |id| ActionV1::Dispute {
        claim: [id; 32],
        objection: [59; 32],
    };
    assert_eq!(disputed.step(26, 25, dispute(11)), Err(R::Unauthorized));
    assert_eq!(disputed.step(27, 25, dispute(10)), Err(R::Unauthorized));
    assert_eq!(disputed, p);
    disputed.step(26, 25, dispute(10)).unwrap();
    let held = disputed.loan.status(p.original.facility, 25).unwrap();
    assert!(held.external[0].unwrap().contested);
    assert_eq!(
        disputed.step(1, 30, ActionV1::Release([10; 32])),
        Err(R::Conflict)
    );
    p.prove(10, 30);
    p.step(1, 30, ActionV1::Release([10; 32])).unwrap();
    assert_eq!(p.supplier, 900);
    assert_eq!(p.loan.outside_titles().count(), 3);
    assert_eq!(
        p.loan
            .status(p.original.facility, 30)
            .unwrap()
            .unresolved_external_claims,
        0
    );
    let completed = p.loan.status(p.original.facility, 30).unwrap().external[0].unwrap();
    assert!(completed.accepted() && completed.backed);
    assert_eq!(completed.finality, Some(FinalityV1::Covered));
    assert_eq!(
        completed.disposition,
        reads::ExternalDispositionV1::Released
    );
    assert_eq!(completed.residual_risk, guidance::SettlementRiskV1::Foreign);
    assert!(!p.loan.parties(&p.original).contains(&actor(26)));
    assert!(p.step(2, 51, outside(49, Cancel)).is_err());
    assert_eq!(p.b.totals.issued, 0);
}

#[test]
fn i13_declined_application_cannot_retain_an_external_claim() {
    let mut p = Pilot::new(sample_mandate());
    p.loan = Loan::open(dock_order().loan.c, &p.original, &actor(6), 10).unwrap();
    p.step(6, 11, ActionV1::Decline).unwrap();
    let status = p.loan.status(p.original.facility, 11).unwrap();
    assert_eq!(status.stage, StageV1::Closed);
    assert_eq!(status.unresolved_external_claims, 0);
}

#[test]
fn i13_pending_pledge_requires_custodian_reconciliation_before_a_refund() {
    use guidance::SettlementChangeV1::*;
    let mut p = dock_order();
    let contract = p.loan.c.schedule[0].settlement.unwrap();
    let consent = contract.consent().unwrap();
    p.step(7, 23, outside(40, consent)).unwrap();
    p.step(3, 23, outside(42, consent)).unwrap();
    p.step(26, 23, outside(48, consent)).unwrap();
    p.step(2, 23, outside(43, pledge(70, 60, 400))).unwrap();
    assert_eq!(p.step(1, 51, ActionV1::Expire), Err(R::Pending));
    assert!(p.step(1, 51, outside(44, Cancel)).is_err());
    let cancel = outside(45, Cancel);
    assert!(completion(&cancel));
    assert!(!completion(&outside(46, Finalize)));
    p.step(2, 51, cancel).unwrap();
    assert!(!p.loan.parties(&p.original).contains(&actor(26)));
    assert_eq!(
        p.loan.status(p.original.facility, 51).unwrap().external[0]
            .unwrap()
            .disposition,
        reads::ExternalDispositionV1::Cancelled
    );
    assert_eq!(
        p.loan
            .status(p.original.facility, 51)
            .unwrap()
            .unresolved_external_claims,
        0
    );
    p.step(1, 81, ActionV1::Expire).unwrap();
    assert_eq!(p.loan.outside_titles().collect::<Vec<_>>(), vec![[70; 32]]);
    assert_eq!(
        p.loan
            .status(p.original.facility, 81)
            .unwrap()
            .unresolved_external_claims,
        0
    );
    assert_eq!(p.loan.stage, StageV1::Closed);
    assert_eq!(p.b.totals, TotalsV1::default());
}

#[test]
fn existing_supplier_payment_retains_title_when_all_later_claims_lapse() {
    let mut p = Pilot::new(sample_mandate());
    p.start();
    p.step(1, 81, ActionV1::Expire).unwrap();
    assert_eq!(p.loan.stage, StageV1::Closed);
    assert_eq!(p.supplier, 400);
    assert_eq!(p.b.totals.released, 0);
    assert!(p.loan.has_paid());
    assert!(p.loan.retained());
}

#[test]
fn g02_a_missed_close_charges_only_the_issued_senior_draw() {
    let m = productive();
    let mut p = Pilot::new(m.clone());
    let mut c = order(&m);
    c.title_until += 100;
    c.due += 100;
    for claim in &mut c.schedule {
        claim.earliest += 100;
        claim.deadline += 100;
        claim.junior = 50;
    }
    p.loan = Loan::open(c, &m, &actor(6), 10).unwrap();
    p.start();
    p.prove(10, 130);
    p.step(1, 130, ActionV1::Release([10; 32])).unwrap();
    // Collecting principal before the next vintage cannot erase historical issue.
    p.step(7, 131, ActionV1::Repay(450)).unwrap();
    let mut x = observation(&m);
    x.quarter = 2;
    x.available_at = 210;
    x.expires_at = 290;
    p.b.observe(x, 210).unwrap();
    let projection = p.b.exposure().guidance.unwrap();
    assert_eq!((projection.carry, projection.budget), (450, 1000));
    assert_eq!((p.b.totals.issued, p.b.totals.retired), (450, 450));
    p.step(6, 211, ActionV1::Expire).unwrap();
    assert_eq!(p.b.exposure().guidance.unwrap(), projection);
    assert_eq!(p.b.totals.reserved_issue, 0);
    assert_eq!(p.b.totals.junior_released, 50);
}

mod reimbursement;
mod state_execution;
mod vectors;

#[test]
fn i18_no_nomination_hold_or_aggregate_debit_and_refunds_go_only_to_signers() {
    let mut p = Pilot::boats(productive());
    assert_eq!(p.loan.c.deposit_total(), Ok(200));
    p.select();
    p.step(1, 20, ActionV1::Reserve).unwrap();
    p.step(6, 21, ActionV1::Deposit).unwrap();
    for i in [15, 13, 14] {
        let signer = actor(i);
        assert!(!p.loan.parties(&p.original).contains(&signer));
        assert_eq!(
            p.step(i, 22, ActionV1::Deposit).unwrap(),
            vec![Cash::Lock(50)]
        );
        assert!(p.loan.parties(&p.original).contains(&signer));
    }
    let before = p.clone();
    assert_eq!(p.step(15, 23, ActionV1::Deposit), Err(R::Duplicate));
    assert_eq!(p.step(7, 23, ActionV1::Deposit), Err(R::Unauthorized));
    assert_eq!(p.step(1, 23, ActionV1::Start), Err(R::Pending));
    assert_eq!(p, before);
    let (stop, auth) = change(&p.original, EconomicActionV1::Terminate, 24);
    p.b.successor(&auth, &stop).unwrap();
    let mut expected = vec![Cash::Refund(actor(6), 200)];
    for (payer, amount) in &p.loan.c.deposits {
        if *payer != actor(16) {
            expected.push(Cash::Refund(payer.clone(), *amount));
        }
    }
    expected.push(Cash::Refund(actor(11), 200));
    assert_eq!(p.step(55, 25, ActionV1::Expire).unwrap(), expected);
    assert!(p.loan.parties(&p.original).is_empty());
    assert_eq!(p.b.totals, TotalsV1::default());
    assert_eq!(p.step(16, 26, ActionV1::Deposit), Err(R::Closed));
}

#[test]
fn i18_advance_roster_binds_amount_order_and_independent_accounts() {
    let m = sample_mandate();
    let p = Pilot::boats(m.clone());
    let mut c = p.loan.c;
    c.deposits.reverse();
    assert_eq!(c.validate(&m), Err(R::Conflict));
    c.deposits = vec![(actor(13), 100); 2];
    assert_eq!(c.validate(&m), Err(R::Conflict));
    for invalid in [1, 2, 3, 4, 5, 6, 8, 9, 11, 12] {
        c.deposits = vec![(actor(invalid), 100)];
        assert_eq!(c.validate(&m), Err(R::Conflict));
    }
    c.deposits = vec![(actor(7), 0)];
    assert_eq!(c.validate(&m), Err(R::InvalidTerms));
    c.deposits = vec![(actor(7), u64::MAX)];
    assert_eq!(c.validate(&m), Err(R::Overflow));
    c.deposits.push((actor(13), 1));
    assert_eq!(c.deposit_total(), Err(R::Overflow));
    c.deposits = (13..30).map(|i| (actor(i), 1)).collect();
    c.deposits.sort();
    assert_eq!(c.validate(&m), Err(R::InvalidTerms));
    c.deposits.pop();
    c.validate(&m).unwrap();
}

#[test]
fn i18_review_and_first_draw_bound_selection_and_approval() {
    let mut m = sample_mandate();
    m.review = 15;
    assert_eq!(order(&m).validate(&m), Err(R::InvalidTerms));
    m.review += 1;
    assert_eq!(order(&m).validate(&m), Ok(()));
    let mut p = Pilot::new(sample_mandate());
    let mut quote = p.quote();
    quote.valid_until = p.loan.c.title_until;
    p.step(11, 12, ActionV1::Quote(quote)).unwrap();
    p.step(12, 13, ActionV1::Refuse([21; 32])).unwrap();
    let last = p.loan.c.schedule[0].earliest;
    let before = p.clone();
    assert_eq!(
        p.step(6, last + 1, ActionV1::Choose(actor(11))),
        Err(R::Expired)
    );
    assert_eq!(p, before);
    p.step(6, last, ActionV1::Choose(actor(11))).unwrap();
    let approval = ActionV1::Approve {
        selection: p.loan.selection().unwrap(),
        evidence: [25; 32],
    };
    let before = p.clone();
    assert_eq!(p.step(7, last + 1, approval.clone()), Err(R::Expired));
    assert_eq!(p, before);
    p.step(7, last, approval).unwrap();
    p.step(7, last + 1, ActionV1::Expire).unwrap();
    assert_eq!(p.loan.stage, StageV1::Closed);
}
