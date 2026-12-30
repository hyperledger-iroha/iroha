//! Exercise the money legs emitted by the order reducer, before State commits them.
use super::super::tests::order;
use super::*;
use guidance::{ObservationV1, PathPolicyV1};

struct Order<'a> {
    terms: &'a MandateV1,
    loan: Loan,
    book: Book,
}

impl<'a> Order<'a> {
    fn open(terms: &'a MandateV1) -> Self {
        let c = order(terms);
        let loan = Loan::open(c.clone(), terms, &c.producer, terms.starts).unwrap();
        let mut book = Book::new(terms).unwrap();
        book.administrator = Some(terms.manager.clone());
        book.totals.administration = terms.limits.administration;
        book.totals.custody = terms.limits.administration;
        Self { terms, loan, book }
    }

    fn apply(&mut self, signer: &AccountId, height: u64, action: ActionV1) -> Result<Vec<Cash>> {
        let mut loan = self.loan.clone();
        let mut book = self.book.clone();
        let op = OperationV1 {
            facility: self.terms.facility,
            mandate: loan.c.mandate,
            business: loan.c.order,
            operation: [u8::try_from(loan.revision + 1).unwrap(); 32],
            prior: loan.revision,
            action,
        };
        let mut cash = Vec::new();
        loan.step(&mut book, self.terms, signer, &op, height, &mut cash)?;
        for leg in &cash {
            match leg {
                Cash::Lock(n) => book.totals.custody = add(book.totals.custody, *n)?,
                Cash::Retire(n) | Cash::Pay(_, n) => {
                    book.totals.custody = sub(book.totals.custody, *n)?;
                }
                Cash::Issue(_, _) => {}
            }
        }
        book.validate()?;
        loan.revision += 1;
        self.loan = loan;
        self.book = book;
        Ok(cash)
    }

    fn reserve(&mut self) {
        use ActionV1::*;
        let c = self.loan.c.clone();
        let m = self.terms;
        let first = &c.providers[0];
        let offer = QuoteV1 {
            application: digest(&c).unwrap(),
            group: [37; 32],
            dealer: c.dealer,
            protection: 200,
            fee: 40,
            valid_until: 30,
            rights: c.rights,
            evidence: [38; 32],
            fx: None,
        };
        self.apply(first, 11, Quote(offer)).unwrap();
        assert_eq!(self.apply(first, 11, Refuse([39; 32])), Err(R::Duplicate));
        self.apply(&c.providers[1], 12, Refuse([39; 32])).unwrap();
        assert_eq!(
            self.apply(&c.producer, 15, Choose(first.clone())),
            Err(R::Pending)
        );
        self.apply(&c.producer, 16, Choose(first.clone())).unwrap();
        let selection = self.loan.selection().unwrap();
        assert_eq!(self.apply(first, 17, Subscribe), Err(R::Pending));
        for actor in [
            &c.buyer,
            &c.supplier,
            &c.inspector,
            &m.auditor,
            &m.custodian,
        ] {
            let evidence = digest(actor).unwrap();
            self.apply(
                actor,
                18,
                Approve {
                    selection,
                    evidence,
                },
            )
            .unwrap();
        }
        let locked = if m.funding == FundingV1::Productive {
            200
        } else {
            1000
        };
        assert_eq!(
            self.apply(first, 19, Subscribe).unwrap(),
            [Cash::Lock(locked)]
        );
        self.apply(&m.manager, 20, Reserve).unwrap();
        assert_eq!(
            (self.book.totals.undrawn, self.book.totals.at_risk),
            (800, 600)
        );
    }

    fn start(&mut self) {
        use ActionV1::*;
        self.reserve();
        let c = self.loan.c.clone();
        let m = self.terms;
        self.apply(&c.producer, 21, Deposit).unwrap();
        assert_eq!(self.apply(&m.manager, 22, Start), Err(R::Pending));
        self.apply(&c.buyer, 23, Deposit).unwrap();
        assert_eq!(
            self.apply(&m.manager, 24, Start).unwrap(),
            [Cash::Pay(c.supplier, 400)]
        );
    }
}

fn inspection(claim: ClaimV1) -> ReleaseV1 {
    ReleaseV1 {
        claim: claim.id,
        condition: claim.condition,
        inspection: [50; 32],
        accepted: true,
    }
}

fn settlement(claim: ClaimV1, status: FinalityV1) -> ActionV1 {
    ActionV1::Reconcile {
        claim: claim.id,
        status,
        evidence: [52; 32],
    }
}

#[test]
fn i18_funded_order_keeps_the_disputed_claim_separate_and_returns_capital_once() {
    use ActionV1::*;
    let m = sample_mandate();
    let c = order(&m);
    let provider = &c.providers[0];
    let mut order = Order::open(&m);
    order.start();
    let first = c.schedule[0];
    let second = c.schedule[1];
    assert_eq!(
        order.apply(&m.manager, 29, Release(first.id)),
        Err(R::Pending)
    );
    order
        .apply(
            &c.buyer,
            30,
            Dispute {
                claim: first.id,
                objection: [44; 32],
            },
        )
        .unwrap();
    assert_eq!(
        order.apply(&m.appeal, 30, Resolve(inspection(first))),
        Err(R::Evidence)
    );
    order
        .apply(&c.inspector, 30, Inspect(inspection(first)))
        .unwrap();
    order
        .apply(&m.custodian, 30, settlement(first, FinalityV1::Covered))
        .unwrap();
    assert_eq!(
        order.apply(&m.manager, 31, Release(first.id)),
        Err(R::Conflict)
    );
    order
        .apply(&c.inspector, 40, Inspect(inspection(second)))
        .unwrap();
    order
        .apply(&m.custodian, 40, settlement(second, FinalityV1::Pending))
        .unwrap();
    assert_eq!(
        order.apply(&m.manager, 40, Release(second.id)),
        Err(R::Evidence)
    );
    order
        .apply(&m.custodian, 41, settlement(second, FinalityV1::Covered))
        .unwrap();
    assert_eq!(
        order.apply(&m.manager, 41, Release(second.id)).unwrap(),
        [Cash::Pay(c.supplier.clone(), 300)]
    );
    assert_eq!(
        order.apply(&m.manager, 42, Release(second.id)),
        Err(R::Duplicate)
    );
    order
        .apply(&m.appeal, 42, Resolve(inspection(first)))
        .unwrap();
    assert_eq!(
        order.apply(&m.manager, 43, Release(first.id)).unwrap(),
        [Cash::Pay(c.supplier, 500)]
    );
    let saved = frame(&order.loan).unwrap();
    assert_eq!(read_frame::<Loan>(&saved).unwrap(), order.loan);
    assert_eq!(order.apply(&c.producer, 50, PayFee), Err(R::Closed));
    assert_eq!(
        order.apply(&c.buyer, 60, Repay(800)).unwrap(),
        [
            Cash::Lock(800),
            Cash::Pay(provider.clone(), 800),
            Cash::Pay(provider.clone(), 200)
        ]
    );
    assert_eq!(
        order.apply(&c.producer, 61, PayFee).unwrap(),
        [Cash::Lock(40), Cash::Pay(provider.clone(), 40)]
    );
    assert_eq!(order.apply(&c.producer, 62, PayFee), Err(R::Closed));
    let t = order.book.totals;
    assert_eq!(
        (
            t.returned, t.fees, t.issued, t.retired, t.at_risk, t.custody
        ),
        (800, 40, 0, 0, 0, t.administration)
    );
    assert_eq!(order.loan.stage, StageV1::Closed);
    order.book.totals.returned -= 1;
    assert_eq!(order.book.validate(), Err(R::Evidence));
}

#[test]
fn i17_missed_start_returns_partial_deposits_and_all_unused_funds_once() {
    use ActionV1::*;
    let m = sample_mandate();
    let c = order(&m);
    let mut order = Order::open(&m);
    order.reserve();
    order.apply(&c.buyer, 21, Deposit).unwrap();
    assert_eq!(order.apply(&m.manager, 50, Expire), Err(R::Pending));
    assert_eq!(
        order.apply(&m.manager, 51, Expire).unwrap(),
        [
            Cash::Pay(c.providers[0].clone(), 800),
            Cash::Pay(c.buyer, 200),
            Cash::Pay(c.providers[0].clone(), 200),
        ]
    );
    assert_eq!(order.apply(&m.manager, 52, Expire), Err(R::Closed));
    assert_eq!(order.loan.stage, StageV1::Closed);
    let t = order.book.totals;
    assert_eq!(
        (t.released, t.undrawn, t.at_risk, t.custody),
        (0, 0, 0, t.administration)
    );
}

fn productive() -> (MandateV1, ObservationV1) {
    let mut m = sample_mandate();
    m.funding = FundingV1::Productive;
    m.limits.gross_issue = 2_000;
    m.limits.period_issue = 1_500;
    let publisher = digest(&m.publisher).unwrap();
    let units = [92; 32];
    m.path = Some(PathPolicyV1 {
        publisher,
        units,
        target: 8_000,
        coefficient_bp: 10_000,
        floor_bp: 0,
        cap_bp: 10_000,
        living_ceiling_bp: 100,
        average_ceiling_bp: 100,
        loss_ceiling_bp: 100,
        band_bp: 10,
        cut_bp: 5000,
        brake_start_bp: 200,
        pause_bp: 1000,
        coverage_target_bp: None,
        minimum_depth: 1,
    });
    let vintage = ObservationV1 {
        publisher,
        units,
        evidence: [93; 32],
        quarter: 0,
        version: 1,
        available_at: 10,
        expires_at: 110,
        disputed: false,
        cash_basket: 1,
        trailing: 4_000,
        living_bp: 0,
        average_bp: 0,
        loss_bp: 0,
        gap_bp: 0,
        depth: 10,
        realizable: 0,
        required: 0,
    };
    (m, vintage)
}

#[test]
fn i16_productive_writeoff_and_linked_recoveries_preserve_the_loss_ceiling() {
    use ActionV1::*;
    let (m, vintage) = productive();
    let c = order(&m);
    let mut order = Order::open(&m);
    order.book.observe(vintage, 10).unwrap();
    order.start();
    assert_eq!(
        (order.book.totals.reserved_issue, order.book.totals.issued),
        (800, 0)
    );
    for claim in &c.schedule {
        let h = claim.earliest;
        order
            .apply(&c.inspector, h, Inspect(inspection(*claim)))
            .unwrap();
        order
            .apply(&m.custodian, h, settlement(*claim, FinalityV1::Covered))
            .unwrap();
        assert_eq!(
            order.apply(&m.manager, h, Release(claim.id)).unwrap(),
            [Cash::Issue(c.supplier.clone(), claim.amount)]
        );
    }
    let report = RecoveryV1 {
        valuation: [3; 32],
        outstanding: 800,
        protected: 200,
    };
    assert_eq!(
        order.apply(&m.manager, 150, Workout([8; 32])),
        Err(R::Pending)
    );
    order.apply(&m.manager, 151, Workout([8; 32])).unwrap();
    assert!(order.apply(&m.manager, 152, WriteOff(report)).is_err());
    assert_eq!(
        order.apply(&m.auditor, 152, WriteOff(report)).unwrap(),
        [Cash::Retire(200)]
    );
    let loss = order.loan.loss.unwrap();
    assert_eq!(
        order.apply(
            &c.producer,
            153,
            Recover {
                loss: [0; 32],
                amount: 1
            }
        ),
        Err(R::Limit)
    );
    assert_eq!(
        order
            .apply(&c.producer, 154, Recover { loss, amount: 600 })
            .unwrap(),
        [Cash::Lock(600), Cash::Retire(600)]
    );
    assert_eq!(
        order.apply(&c.producer, 155, Recover { loss, amount: 1 }),
        Err(R::Limit)
    );
    let t = order.book.totals;
    assert_eq!(
        (
            t.issued,
            t.retired,
            t.realized,
            t.recovered,
            t.outstanding,
            t.reserved_issue,
            t.custody
        ),
        (800, 800, 600, 600, 0, 0, t.administration)
    );
    let saved = frame(&order.book).unwrap();
    assert_eq!(read_frame::<Book>(&saved).unwrap(), order.book);
}

#[test]
fn disputed_guidance_blocks_new_reservations_and_expiry_frees_the_unused_slot() {
    let (m, mut vintage) = productive();
    let mut pilot = Order::open(&m);
    pilot.book.observe(vintage, 10).unwrap();
    assert_eq!(pilot.book.observe(vintage, 10), Err(R::Stale));
    vintage.version += 1;
    vintage.disputed = true;
    pilot.book.observe(vintage, 10).unwrap();
    let before = pilot.book.clone();
    assert_eq!(
        pilot.book.reserve(&m, &pilot.loan.c, 200, 10),
        Err(R::Conflict)
    );
    assert_eq!(pilot.book, before);
    vintage.version += 1;
    vintage.disputed = false;
    pilot.book.observe(vintage, 10).unwrap();
    pilot.reserve();
    pilot.apply(&m.manager, 51, ActionV1::Expire).unwrap();
    assert_eq!(pilot.book.totals.reserved_issue, 0);
    let mut next = order(&m);
    next.order = [97; 32];
    next.quote_until = 55;
    for claim in &mut next.schedule {
        claim.earliest = 60;
        claim.deadline = 80;
    }
    pilot.book.reserve(&m, &next, 200, 56).unwrap();
}

#[test]
fn handoff_checks_the_certificate_and_never_changes_the_manager_by_amendment() {
    let m = sample_mandate();
    let mut book = Book::new(&m).unwrap();
    let mut next = m.clone();
    next.predecessor = Some(m.id().unwrap());
    next.sequence += 1;
    next.manager = order(&m).producer;
    let mut authority = AuthorizationV1 {
        root: next.root,
        facility: next.facility,
        sequence: next.sequence,
        mandate: next.id().unwrap(),
        predecessor: next.predecessor,
        action: EconomicActionV1::Amend,
        certificate: [0; 32],
        activated_at: 90,
    };
    assert_eq!(book.successor(&authority, &next), Err(R::Unauthorized));
    authority.certificate = [66; 32];
    assert_eq!(book.successor(&authority, &next), Err(R::Unauthorized));
    authority.action = EconomicActionV1::Transfer;
    assert_eq!(book.successor(&authority, &next), Err(R::Unauthorized));
    assert_eq!(book.terms, m);
    next.manager = m.manager.clone();
    authority.mandate = next.id().unwrap();
    authority.action = EconomicActionV1::Terminate;
    book.successor(&authority, &next).unwrap();
    assert!(!book.admits(91));
}

#[test]
fn nonloan_powers_cannot_fund_an_order() {
    for funding in [FundingV1::Purchase, FundingV1::Stabilization] {
        let mut m = sample_mandate();
        m.funding = funding;
        let c = order(&m);
        assert_eq!(Book::new(&m), Err(R::Unauthorized));
        assert_eq!(
            Loan::open(c.clone(), &m, &c.producer, 10),
            Err(R::Unauthorized)
        );
    }
}
