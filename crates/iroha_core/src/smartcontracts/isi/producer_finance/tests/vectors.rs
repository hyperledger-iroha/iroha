//! Fixture-driven Core transitions. Each projection receives only the inputs.
//! The independent cash accounts below track transfers outside the order (sale
//! proceeds and production costs) separately from the facility's cash legs.
use super::*;
use norito::{json, json::Value};

mod comparison_vectors;
mod guidance_vectors;
mod monetary;
mod servicing_vectors;
mod settlement_vectors;

fn case(id: &str, project: impl FnOnce(&Value) -> Value) {
    let cases: Value = norito::json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/governance/parliament_economics_v1.json"
    )))
    .unwrap();
    let actual = project(&cases[id]["given"]);
    assert_eq!(actual, cases[id]["expect"], "{id}");
}

fn amount(g: &Value, key: &str) -> u64 {
    g[key].as_u64().unwrap_or_else(|| panic!("invalid {key}"))
}

fn amounts(g: &Value, key: &str) -> Vec<u64> {
    norito::json::from_value(g[key].clone()).unwrap()
}

enum LedgerRecord {
    Step(Vec<u8>, Vec<u8>),
    Advance(Vec<u8>),
}

struct Ledger {
    world: crate::state::World,
    replay: journal::Replay,
    mandates: BTreeMap<Id, MandateV1>,
    records: Vec<LedgerRecord>,
    balances: BTreeMap<AccountId, u64>,
    initial: u64,
    held: u64,
}

impl Ledger {
    fn new(m: &MandateV1, sources: &[(u8, u64)]) -> Self {
        let mut balances = BTreeMap::from([(m.manager.clone(), m.limits.administration)]);
        for &(payer, n) in sources {
            assert!(balances.insert(actor(payer), n).is_none());
        }
        let mut ledger = Self {
            world: crate::state::World::default(),
            replay: journal::Replay::new(m, m.starts - 1).unwrap(),
            mandates: BTreeMap::from([(m.id().unwrap(), m.clone())]),
            records: Vec::new(),
            initial: balances.values().sum(),
            balances,
            held: 0,
        };
        ledger
            .step(m.facility, 1, 10, ActionV1::FundAdministration)
            .unwrap();
        if m.path.is_some() {
            ledger
                .step(m.facility, 5, 10, ActionV1::Observe(observation(m)))
                .unwrap();
        }
        ledger
    }

    fn advance(&mut self, next: &MandateV1, auth: &AuthorizationV1) -> Result<()> {
        self.replay.advance(next, auth)?;
        assert!(self.mandates.insert(next.id()?, next.clone()).is_none());
        self.records.push(LedgerRecord::Advance(frame(auth)?));
        self.check();
        Ok(())
    }

    // Replay from the grant without borrowing any live loan or book. A hostile
    // restart changes just the signer on the last entry and retains the receipt.
    fn restart(&mut self, last_signer: Option<u8>) -> Result<()> {
        let first = self.mandates.values().find(|m| m.sequence == 1).unwrap();
        let network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(first.root)),
        );
        let mut replay = journal::Replay::new(first, first.starts - 1)?;
        for (index, record) in self.records.iter().enumerate() {
            match record {
                LedgerRecord::Advance(bytes) => {
                    let auth: AuthorizationV1 = read_frame(bytes)?;
                    replay.advance(&self.mandates[&auth.mandate], &auth)?;
                }
                LedgerRecord::Step(bytes, result) => {
                    let mut entry: Entry = read_frame(bytes)?;
                    if index + 1 == self.records.len()
                        && let Some(who) = last_signer
                    {
                        entry.signer = actor(who);
                    }
                    replay.verify(
                        &self.world.view(),
                        &network,
                        &self.mandates[&entry.request.mandate],
                        &entry,
                        &read_frame(result)?,
                    )?;
                }
            }
        }
        assert_eq!(replay.loans, self.replay.loans);
        assert_eq!(replay.origins, self.replay.origins);
        assert_eq!(replay.book, self.replay.book);
        self.replay = replay;
        self.check();
        Ok(())
    }

    fn transfer(&mut self, from: u8, to: u8, n: u64) {
        let balance = self.balances.get_mut(&actor(from)).unwrap();
        *balance = balance.checked_sub(n).unwrap();
        *self.balances.entry(actor(to)).or_default() += n;
        self.check();
    }

    fn check(&self) {
        let b = &self.replay.book;
        let mut claims = restore::Reconciliation::default();
        for loan in self.replay.loans.values() {
            let original = &self.mandates[&loan.c.mandate];
            loan.validate(original).unwrap();
            claims.include(loan, original).unwrap();
        }
        claims.check(b).unwrap();
        assert_eq!(b.totals.custody, self.held);
        assert_eq!(
            self.balances.values().sum::<u64>() + self.held,
            self.initial + b.totals.issued - b.totals.retired
        );
    }

    // Apply to an unpublished copy, then replay the framed entry against its
    // predecessor. A refusal must leave every balance and live claim intact.
    fn step(
        &mut self,
        id: Id,
        who: u8,
        height: u64,
        action: ActionV1,
    ) -> Result<FacilityReceiptV1> {
        let mut next = self.replay.book.clone();
        let active = next.terms.id()?;
        let previous = self.replay.loans.get(&id).cloned();
        // Servicing remains bound to the original order, even after a cutover.
        let mandate = previous.as_ref().map_or(active, |loan| loan.c.mandate);
        let m = self.mandates.get(&mandate).ok_or(R::Stale)?.clone();
        let prior = if id == m.facility {
            next.revision
        } else {
            previous.as_ref().map_or(0, |loan| loan.revision)
        };
        let signer = actor(who);
        let request = OperationV1 {
            mandate,
            facility: m.facility,
            business: id,
            prior,
            operation: digest(&(
                (active, mandate, signer.clone()),
                (id, prior, height, action.clone()),
            ))?,
            action,
        };
        let applied = apply_entry(
            &mut next,
            &m,
            &signer,
            &request,
            previous,
            height,
            journal::CivicStep::default(),
        );
        let Applied {
            order,
            cash,
            receipt,
        } = applied.inspect_err(|_| self.check())?;
        let network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(m.root)),
        );
        let entry = Entry {
            active,
            signer,
            request,
            cash,
            observation: None,
        };
        let bytes = frame(&entry)?;
        let entry: Entry = read_frame(&bytes)?;
        self.replay
            .verify(&self.world.view(), &network, &m, &entry, &receipt)?;
        self.records
            .push(LedgerRecord::Step(bytes, frame(&receipt)?));
        assert_eq!(next, self.replay.book);
        assert_eq!(order.as_ref(), self.replay.loans.get(&id));
        // Keep signed reads available at every successful commissioning
        // revision, including partially cancelled and overdue orders.
        if let Some(loan) = order.as_ref().filter(|l| l.stage == StageV1::Commissioning) {
            let stored = Some(loan.status(m.facility, height).unwrap());
            let observed = reads::OrderReadV1::project(network, height, id, stored).unwrap();
            assert_eq!(observed.status, stored);
        }
        for leg in entry.cash {
            match leg {
                Cash::Lock(n) => {
                    let balance = self.balances.get_mut(&entry.signer).unwrap();
                    *balance = balance.checked_sub(n).expect("unfunded debit");
                    self.held += n;
                }
                Cash::Pay(to, n) | Cash::Advance(to, n) | Cash::Refund(to, n) => {
                    self.held = self.held.checked_sub(n).unwrap();
                    *self.balances.entry(to).or_default() += n;
                }
                Cash::Issue(to, n) => *self.balances.entry(to).or_default() += n,
                Cash::Retire(n) => self.held = self.held.checked_sub(n).unwrap(),
                Cash::Reserved(..) => panic!("no receiving restriction in these vectors"),
            }
        }
        self.check();
        Ok(receipt)
    }

    fn subscribe(&mut self, orders: &[(&CommitmentV1, u64)]) {
        for &(c, protection) in orders {
            let id = c.order;
            self.step(id, 6, 11, ActionV1::Apply(c.clone())).unwrap();
            let quote = QuoteV1 {
                application: digest(c).unwrap(),
                group: [37; 32],
                dealer: c.dealer,
                protection,
                fee: self.replay.book.terms.limits.fee,
                valid_until: 29,
                rights: c.rights,
                evidence: [77; 32],
                fx: None,
            };
            self.step(id, 11, 11, ActionV1::Quote(quote)).unwrap();
            self.step(id, 12, 11, ActionV1::Refuse([20; 32])).unwrap();
        }
        for &(c, _) in orders {
            let id = c.order;
            self.step(id, 6, 18, ActionV1::Choose(actor(11))).unwrap();
            let selection = self.replay.loans[&id].selection().unwrap();
            for i in [7, 8, 9, 2, 3] {
                self.step(
                    id,
                    i,
                    18,
                    ActionV1::Approve {
                        selection,
                        evidence: [i; 32],
                    },
                )
                .unwrap();
            }
            self.step(id, 11, 18, ActionV1::Subscribe).unwrap();
            assert_eq!(
                self.step(id, 11, 18, ActionV1::Subscribe),
                Err(R::Duplicate)
            );
        }
    }

    fn release(&mut self, c: &CommitmentV1, index: usize) -> TotalsV1 {
        let row = c.schedule[index];
        let h = row.earliest;
        let id = c.order;
        let pay = ActionV1::Release(row.id);
        assert_eq!(self.step(id, 1, h, pay.clone()), Err(R::Evidence));
        self.step(
            id,
            9,
            h,
            ActionV1::Inspect(ReleaseV1 {
                claim: row.id,
                condition: row.condition,
                inspection: digest(&(c.order, row.id, row.condition)).unwrap(),
                accepted: true,
            }),
        )
        .unwrap();
        self.step(
            id,
            2,
            h,
            ActionV1::Reconcile {
                claim: row.id,
                status: FinalityV1::Covered,
                evidence: [41; 32],
            },
        )
        .unwrap();
        self.step(id, 1, h, pay).unwrap().totals
    }

    fn loss(&mut self, c: &CommitmentV1, protected: u64) -> Id {
        let h = c.due + 1;
        self.step(c.order, 1, h, ActionV1::Workout([72; 32]))
            .unwrap();
        let outstanding = self.replay.loans[&c.order].outstanding;
        self.step(
            c.order,
            3,
            h + 1,
            ActionV1::WriteOff(RecoveryV1 {
                outstanding,
                protected,
                valuation: [73; 32],
            }),
        )
        .unwrap()
        .operation
    }
}

// The observation in these tests has 4000 units of trailing output. A four
// quarter path gap of 4n and a matching annual cap permit exactly n this period.
fn mandate_for(n: u64, principal: u64, fee: u64) -> MandateV1 {
    let mut m = productive();
    m.limits.lifetime = principal;
    m.limits.outstanding = principal;
    m.limits.cluster = principal;
    m.limits.period_issue = n;
    m.limits.gross_issue = n;
    m.limits.loss = n;
    m.limits.fee = fee;
    let path = m.path.as_mut().unwrap();
    path.target = 4000 + n * 4;
    path.cap_bp = u32::try_from(n * 10).unwrap();
    m
}

fn one_draw(m: &MandateV1, id: u8, amount: u64) -> CommitmentV1 {
    let mut c = order(m);
    c.order = filed(m, id);
    c.title = [id + 1; 32];
    c.own = 0;
    c.deposits.clear();
    c.principal = amount;
    c.schedule.truncate(1);
    c.schedule[0].id = [id + 2; 32];
    c.schedule[0].amount = amount;
    c
}

#[test]
fn i10_terms_and_cash_waterfalls() {
    case("I10", |g| {
        let principal = amount(g, "advance_xor");
        let junior = amount(g, "junior_xor");
        let price = amount(g, "order_xor");
        let mut m = mandate_for(principal - junior, principal, amount(g, "fee_xor"));
        m.limits.term_days = amount(g, "term_cap_days").try_into().unwrap();
        let mut c = one_draw(&m, 40, principal);
        c.schedule[0].junior = junior;
        let allowed: Vec<_> = amounts(g, "terms_days")
            .into_iter()
            .map(|days| {
                let mut probe = c.clone();
                probe.days = days.try_into().unwrap();
                match Loan::open(probe, &m, &c.producer, 11) {
                    Ok(_) => true,
                    Err(R::InvalidTerms) => false,
                    Err(e) => panic!("wrong term refusal {e:?}"),
                }
            })
            .collect();
        let sell = |proceeds| {
            let mut l = Ledger::new(&m, &[(11, junior), (7, proceeds)]);
            l.subscribe(&[(&c, 0)]);
            l.step(c.order, 1, 20, ActionV1::Reserve).unwrap();
            l.step(c.order, 1, 21, ActionV1::Start).unwrap();
            l.release(&c, 0);
            assert_eq!(l.balances[&c.supplier], principal);
            l.transfer(7, 6, proceeds);
            l.step(c.order, 6, 60, ActionV1::Repay(principal.min(proceeds)))
                .unwrap();
            l
        };
        let mut success = sell(price);
        let paid = success
            .step(c.order, 6, 61, ActionV1::PayFee)
            .unwrap()
            .totals;
        let mut failure = sell(amount(g, "recovery_xor"));
        failure.loss(&c, 0);
        assert_eq!(
            failure.step(c.order, 6, 153, ActionV1::PayFee),
            Err(R::Closed)
        );
        let t = failure.replay.book.totals;
        assert_eq!((t.returned, t.fees), (0, 0));
        json!({"term_allowed":allowed,
          "success_burn_junior_producer_xor": [(paid.retired), (success.balances[&actor(11)]), (success.balances[&actor(6)])],
          "failure_burn_junior_loss_residual_xor": [(t.retired), (t.junior_lost), (t.issued - t.retired)]})
    });
}

#[test]
fn i16_existing_loss_live_reservations_and_ordered_races() {
    case("I16", |g| {
        let prior = amount(g, "prior_xor");
        let issued = amount(g, "issued_xor");
        let reserved = amount(g, "reserved_xor");
        let protected = issued - reserved;
        let requests = amounts(g, "ordered_requests_xor");
        let probes = amounts(g, "next_exposures_xor");
        // Leave issue and outstanding authority for every probe. Loss authority
        // alone must account for the refusals at the end of the exercise.
        let ceiling = prior + issued + probes.iter().chain(&requests).sum::<u64>();
        let mut m = mandate_for(ceiling, ceiling, 0);
        m.limits.loss = amount(g, "loss_limit_xor");
        let mut old = one_draw(&m, 40, prior);
        old.due = 81;
        // The performing receivable has full independent cash backing. Only
        // the uncovered tranche consumes loss room alongside the old default.
        let secured = one_draw(&m, 50, protected);
        let open = one_draw(&m, 60, reserved);
        let mut l = Ledger::new(&m, &[(11, protected), (7, issued)]);
        l.subscribe(&[(&old, 0), (&secured, protected), (&open, 0)]);
        for c in [&old, &secured, &open] {
            l.step(c.order, 1, 20, ActionV1::Reserve).unwrap();
            l.step(c.order, 1, 20, ActionV1::Start).unwrap();
        }
        for c in [&old, &secured, &open] {
            l.release(c, 0);
        }
        l.loss(&old, 0);
        let room = |b: &Book| m.limits.loss - b.totals.realized - b.totals.at_risk;
        let before = room(&l.replay.book);
        assert_eq!(l.replay.book.totals.realized, prior);
        assert_eq!(l.replay.book.totals.at_risk, reserved);
        assert_eq!(l.replay.book.totals.issued - prior, issued);
        for n in amounts(g, "retirements_xor") {
            let at = l.replay.book.totals.retired;
            let part = n.min(l.replay.loans[&secured.order].outstanding);
            if part != 0 {
                l.step(secured.order, 7, 90, ActionV1::Repay(part)).unwrap();
            }
            if n != part {
                l.step(open.order, 7, 90, ActionV1::Repay(n - part))
                    .unwrap();
            }
            assert_eq!(l.replay.book.totals.retired - at, n);
        }
        l.loss(&open, 0);
        let after = room(&l.replay.book);
        let t = l.replay.book.totals;
        let unretired = t.issued - prior - t.retired;
        assert_eq!(t.realized - prior, unretired);
        assert_eq!((t.at_risk, t.outstanding), (0, 0));
        assert_eq!(l.balances[&actor(8)], prior + issued);
        let mut close = observation(&m);
        close.quarter = 1;
        close.available_at = 153;
        close.expires_at = 200;
        l.step(m.facility, 5, 153, ActionV1::Observe(close))
            .unwrap();

        let try_reserve = |b: &mut Book, id, n| {
            let mut next = one_draw(&m, id, n);
            next.quote_until = 158;
            next.title_until = 195;
            next.due = 205;
            next.schedule[0].earliest = 170;
            next.schedule[0].deadline = 195;
            let initial = b.clone();
            match b.reserve(&m, &next, 0, 160) {
                Ok(()) => {
                    assert_eq!(b.totals.at_risk - initial.totals.at_risk, n);
                    assert_eq!(b.totals.reserved_issue - initial.totals.reserved_issue, n);
                    n
                }
                Err(R::Limit) => {
                    assert_eq!(*b, initial);
                    0
                }
                Err(e) => panic!("unexpected reservation refusal {e:?}"),
            }
        };
        let allowed: Vec<_> = probes
            .into_iter()
            .map(|n| try_reserve(&mut l.replay.book.clone(), 70, n) == n)
            .collect();
        let race = |ids: [u8; 2]| {
            let mut book = l.replay.book.clone();
            let ordered: Vec<_> = ids
                .into_iter()
                .zip(&requests)
                .map(|(id, &n)| try_reserve(&mut book, id, n))
                .collect();
            (ordered, room(&book))
        };
        assert_eq!(requests.len(), 2);
        let (ordered, unreserved) = race([70, 80]);
        assert_eq!(race([80, 70]), (ordered.clone(), unreserved));
        json!({"unretired_xor":unretired,"before_close_xor":before,"after_close_xor":after,
          "individually_allowed":allowed,"ordered_reservations_xor":ordered,"unreserved_xor":unreserved})
    });
}

#[test]
fn i18_both_funding_sources_and_both_sale_outcomes() {
    for reverse in [false, true] {
        case("I18", |g| {
            let funded = samples(g, false, reverse);
            let issued = samples(g, true, reverse);
            for key in [
                "maximum_uncovered_xor",
                "approved_draws_xor",
                "firm_dealer_bid_xor",
                "success_residual_xor",
                "owner_net_xor",
            ] {
                assert_eq!(funded[key], issued[key], "{key}");
            }
            assert_eq!(funded["failure_remaining_supply_xor"].as_u64(), Some(0));
            assert!(
                amounts(&funded, "approved_issuance_xor")
                    .iter()
                    .all(|n| *n == 0)
            );
            issued
        });
    }
}

fn samples(g: &Value, productive_mode: bool, reverse: bool) -> Value {
    let owner = amount(g, "owner_xor");
    let per_boat = amount(g, "per_boat_xor");
    let boats: u8 = amount(g, "boats").try_into().unwrap();
    let advances = u64::from(boats) * per_boat;
    let gross = amount(g, "samples_xor");
    let first = gross - owner - advances;
    let report = amount(g, "test_xor");
    let principal = first + report;
    let stake = amount(g, "locked_first_loss_xor");
    let dealer = gross - amount(g, "supplier_keeps_xor");
    let proceeds = amount(g, "order_xor") - advances;
    let mut sources = vec![
        (6, owner),
        (7, proceeds),
        (11, stake + if productive_mode { 0 } else { principal }),
    ];
    let mut payers: Vec<_> = (13..13 + boats).collect();
    sources.extend(payers.iter().map(|&i| (i, per_boat)));
    if reverse {
        payers.reverse();
    }
    let open = |room| {
        let mut m = if productive_mode {
            productive()
        } else {
            sample_mandate()
        };
        m.limits.loss = room;
        m.limits.fee = amount(g, "fee_xor");
        let mut c = order(&m);
        c.deposits = payers.iter().map(|&i| (actor(i), per_boat)).collect();
        c.deposits.sort();
        c.own = owner;
        c.principal = principal;
        c.dealer = dealer;
        c.schedule[0].amount = first;
        c.schedule[1].amount = report;
        let mut l = Ledger::new(&m, &sources);
        l.subscribe(&[(&c, stake)]);
        (l, c)
    };
    let mut approved = Vec::new();
    for room in amounts(g, "loss_room_xor") {
        let (mut l, c) = open(room);
        match l.step(c.order, 1, 20, ActionV1::Reserve) {
            Ok(r) => {
                assert_eq!(r.totals.issued, 0);
                assert_eq!(r.totals.at_risk, principal - stake);
                assert_eq!(r.totals.undrawn, principal);
                approved.push(r.totals.reserved_issue);
            }
            Err(R::Limit) => {
                assert_eq!(l.step(c.order, 1, 21, ActionV1::Start), Err(R::Closed));
                let t = l.step(c.order, 6, 30, ActionV1::Expire).unwrap().totals;
                assert_eq!((t.custody, t.issued, t.released), (t.administration, 0, 0));
                for &(who, n) in &sources {
                    assert_eq!(l.balances[&actor(who)], n);
                }
                approved.push(0);
            }
            Err(e) => panic!("unexpected refusal {e:?}"),
        }
    }
    let draw = || {
        let (mut l, c) = open(principal - stake);
        let id = c.order;
        let reserved = l.step(id, 1, 20, ActionV1::Reserve).unwrap().totals;
        assert_eq!(
            reserved.reserved_issue,
            if productive_mode { principal } else { 0 }
        );
        l.step(id, 6, 21, ActionV1::Deposit).unwrap();
        assert_eq!(l.step(id, 1, 21, ActionV1::Start), Err(R::Pending));
        for &i in &payers {
            l.step(id, i, 22, ActionV1::Deposit).unwrap();
        }
        l.step(id, 1, 23, ActionV1::Start).unwrap();
        assert_eq!(l.balances[&actor(8)], owner + advances);
        assert_eq!(
            l.step(id, 1, 29, ActionV1::Release(c.schedule[0].id)),
            Err(R::Pending)
        );
        let samples = l.release(&c, 0);
        assert_eq!(l.balances[&actor(8)], gross);
        assert_eq!(
            l.step(id, 1, 31, ActionV1::Release(c.schedule[0].id)),
            Err(R::Duplicate)
        );
        // Delivery of the agreed report earns its draw even on the no-sale path.
        let both = l.release(&c, 1);
        assert_eq!(l.balances[&actor(8)], gross + report);
        assert_eq!(
            l.step(id, 1, 41, ActionV1::Release(c.schedule[1].id)),
            Err(R::Closed)
        );
        assert_eq!(both.issued, if productive_mode { principal } else { 0 });
        assert_eq!(both.custody, both.administration + stake);
        (
            l,
            c,
            reserved.at_risk,
            vec![samples.released, both.released - samples.released],
        )
    };
    let (mut sale, c, maximum, draws) = draw();
    sale.transfer(7, 6, proceeds);
    sale.transfer(6, 17, amount(g, "additional_cost_xor"));
    sale.step(c.order, 6, 60, ActionV1::Repay(principal))
        .unwrap();
    let paid = sale.step(c.order, 6, 61, ActionV1::PayFee).unwrap().totals;
    assert_eq!(
        (paid.retired, paid.custody),
        (paid.issued, paid.administration)
    );
    assert_eq!(paid.returned + paid.retired, principal);
    let residual = sale.balances[&actor(6)];
    let net = i64::try_from(residual).unwrap() - i64::try_from(owner).unwrap();

    let (mut failure, c, _, _) = draw();
    let loss = failure.loss(&c, stake);
    let t = failure.replay.book.totals;
    let remaining = t.issued - t.retired;
    assert_eq!(remaining, if productive_mode { maximum } else { 0 });
    assert_eq!(
        (t.realized, t.returned + t.retired, t.fees),
        (maximum, stake, 0)
    );
    assert_eq!(
        failure.step(
            c.order,
            7,
            153,
            ActionV1::Recover {
                loss: [66; 32],
                amount: 1
            }
        ),
        Err(R::Limit)
    );
    for n in [1, maximum - 1] {
        failure
            .step(c.order, 7, 154, ActionV1::Recover { loss, amount: n })
            .unwrap();
    }
    assert_eq!(
        failure.step(c.order, 7, 155, ActionV1::Recover { loss, amount: 1 }),
        Err(R::Closed)
    );
    let recovered = failure.replay.book.totals;
    assert_eq!(
        (recovered.realized, recovered.recovered),
        (maximum, maximum)
    );
    assert_eq!(recovered.issued, recovered.retired);
    json!({"maximum_uncovered_xor":maximum,"approved_issuance_xor":approved,
        "approved_draws_xor":draws,"firm_dealer_bid_xor":(c.dealer),
        "success_residual_xor":residual,"owner_net_xor":net,"failure_remaining_supply_xor":remaining})
}

#[test]
fn i18_original_mandate_does_not_turn_silence_or_withdrawal_into_refusal() {
    let m = sample_mandate();
    let id = m.id().unwrap();
    let mut ledger = Ledger::new(&m, &[]);
    for code in [41, 51, 61, 71] {
        let c = one_draw(&m, code, 800);
        ledger
            .step(c.order, 6, 11, ActionV1::Apply(c.clone()))
            .unwrap();
        match code {
            41 => {
                for provider in [11, 12] {
                    ledger
                        .step(c.order, provider, 11, ActionV1::Refuse([42; 32]))
                        .unwrap();
                }
            }
            51 => {
                let quote = QuoteV1 {
                    application: digest(&c).unwrap(),
                    group: [37; 32],
                    dealer: c.dealer,
                    protection: 200,
                    fee: 40,
                    valid_until: 29,
                    rights: c.rights,
                    evidence: [77; 32],
                    fx: None,
                };
                ledger
                    .step(c.order, 11, 11, ActionV1::Quote(quote))
                    .unwrap();
            }
            61 => {
                ledger
                    .step(c.order, 11, 11, ActionV1::Refuse([33; 32]))
                    .unwrap();
            }
            _ => continue,
        }
        assert_eq!(
            ledger.step(c.order, 11, 11, ActionV1::Decline),
            Err(R::Unauthorized)
        );
        ledger.step(c.order, 6, 11, ActionV1::Decline).unwrap();
        assert_eq!(
            ledger.step(c.order, 6, 11, ActionV1::Decline),
            Err(R::Closed)
        );
    }
    let old = &ledger.replay.origins[&id];
    assert_eq!(old.outcomes.live, 1);
    assert_eq!(old.outcomes.lapsed, 0);
    let (amended, authorization) = change(&m, EconomicActionV1::Amend, 12);
    ledger.advance(&amended, &authorization).unwrap();
    ledger.step(filed(&m, 71), 9, 13, ActionV1::Expire).unwrap();
    let counts = ledger.replay.origins[&id].outcomes;
    assert_eq!(
        counts,
        reads::ApplicationOutcomesV1 {
            filed: 4,
            refused: 1,
            declined: 1,
            withdrawn: 1,
            lapsed: 1,
            ..Default::default()
        }
    );
    assert_eq!(
        ledger.replay.origins[&authorization.mandate],
        reads::MandateSummaryV1::new(&amended).unwrap()
    );
    assert_eq!(ledger.replay.book.totals.released, 0);
}

#[test]
fn i17_provider_can_surrender_only_its_earned_fee_after_sunset() {
    for (terminated, transferred) in [(false, false), (true, false), (true, true)] {
        let m = sample_mandate();
        let c = one_draw(&m, 41, 800);
        let mut ledger = Ledger::new(&m, &[(7, 800), (11, 1000)]);
        ledger.subscribe(&[(&c, 200)]);
        ledger.step(c.order, 1, 19, ActionV1::Reserve).unwrap();
        ledger.step(c.order, 1, 20, ActionV1::Start).unwrap();
        ledger.release(&c, 0);
        let waive = ActionV1::WaiveFee(m.limits.fee);
        assert_eq!(ledger.step(c.order, 11, 40, waive.clone()), Err(R::Closed));
        ledger.step(c.order, 7, 41, ActionV1::Repay(800)).unwrap();
        let (paused, pause) = change(&m, EconomicActionV1::Suspend, 42);
        ledger.advance(&paused, &pause).unwrap();
        assert_eq!(ledger.step(c.order, 11, 43, waive.clone()), Err(R::Pending));
        let (resumed, resume) = change(&paused, EconomicActionV1::Resume, 44);
        ledger.advance(&resumed, &resume).unwrap();
        assert_eq!(ledger.step(c.order, 11, 45, waive.clone()), Err(R::Pending));
        let at = if terminated {
            let (next, auth) = change(&resumed, EconomicActionV1::Terminate, 46);
            ledger.advance(&next, &auth).unwrap();
            if transferred {
                let (successor, transfer) = change(&next, EconomicActionV1::Transfer, 47);
                ledger.advance(&successor, &transfer).unwrap();
            }
            48
        } else {
            assert_eq!(
                ledger.step(c.order, 11, m.expires, waive.clone()),
                Err(R::Pending)
            );
            m.expires + 1
        };
        let before = ledger.replay.book.totals;
        assert_eq!(
            ledger.step(m.facility, 8, at, ActionV1::CloseAdministration),
            Err(R::Pending)
        );
        for signer in [1, 2, 6, 7, 12, 33] {
            assert_eq!(
                ledger.step(c.order, signer, at, waive.clone()),
                Err(R::Unauthorized)
            );
        }
        for fee in [0, m.limits.fee - 1, m.limits.fee + 1] {
            assert_eq!(
                ledger.step(c.order, 11, at, ActionV1::WaiveFee(fee)),
                Err(R::InvalidTerms)
            );
        }
        assert_eq!(ledger.replay.book.pending_fees, m.limits.fee);
        let receipt = ledger.step(c.order, 11, at, waive.clone()).unwrap();
        assert_eq!(receipt.totals, before);
        assert_eq!(receipt.stage, StageV1::Closed);
        let row = ledger.replay.loans[&c.order]
            .status(m.facility, at)
            .unwrap();
        assert_eq!((row.fee_waived, row.fees_paid), (m.limits.fee, 0));
        assert_eq!(ledger.replay.book.pending_fees, 0);
        assert_eq!(ledger.replay.origins[&c.mandate].outcomes.repaid, 1);
        assert_eq!(ledger.step(c.order, 11, at, waive), Err(R::Closed));
        assert_eq!(
            ledger.step(c.order, 6, at, ActionV1::PayFee),
            Err(R::Closed)
        );
        ledger
            .step(
                m.facility,
                if transferred { 1 } else { 8 },
                at,
                ActionV1::CloseAdministration,
            )
            .unwrap();
        assert_eq!(ledger.held, 0);
        assert_eq!(ledger.balances[&actor(11)], 1000);
    }
}
