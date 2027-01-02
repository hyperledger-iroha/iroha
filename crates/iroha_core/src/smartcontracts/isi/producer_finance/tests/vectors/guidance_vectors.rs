//! G01–G03 through the facility ledger. Measure available principal by making
//! real reservations on isolated copies, without looking at private counters.
use super::*;
use guidance::{
    BASIS, BrakeStateV1, ClearingPolicyV1, CostPurposeV1, ObservationV1, PaidApplicationV1,
    PaidBatchV1, PaidCostV1, PriorityV1,
};

mod commissioning;

fn vintage(m: &MandateV1, quarter: u64) -> ObservationV1 {
    let available_at = m.starts + quarter * m.limits.period;
    ObservationV1 {
        quarter,
        available_at,
        expires_at: available_at + m.limits.period,
        ..observation(m)
    }
}

#[test]
fn g01_guidance_admission_and_independent_factors() {
    case("G01", |g| {
        let mut m = productive();
        let p = m.path.as_mut().unwrap();
        p.target = amount(g, "target");
        p.coefficient_bp = u32::try_from(amount(g, "coefficient_percent") * 100).unwrap();
        p.living_ceiling_bp = i32::try_from(amount(g, "ceiling_bp")).unwrap();
        p.band_bp = u32::try_from(amount(g, "band_bp")).unwrap();
        p.brake_start_bp = u32::try_from(amount(g, "brake_start_bp")).unwrap();
        p.pause_bp = u32::try_from(amount(g, "pause_bp")).unwrap();
        let policy = *p;
        assert_eq!(
            Book::new(&m).unwrap().guidance_period(m.starts),
            Err(R::Evidence)
        );
        let mut ledger = Ledger::new(&m, &[]);
        // The selected cut removes the entire budget. With full coverage,
        // a flat market and no losses, only living costs can close admission.
        let mut active = Vec::new();
        for (i, living) in amounts(g, "inflation_bp").into_iter().enumerate() {
            let mut x = vintage(&m, u64::try_from(i).unwrap());
            // First correct the opening vintage installed by the funded fixture.
            if i == 0 {
                x.version += 1;
                assert_eq!(
                    ledger.step(m.facility, 1, x.available_at, ActionV1::Observe(x)),
                    Err(R::Unauthorized)
                );
            }
            x.trailing = amount(g, "trailing");
            x.living_bp = i32::try_from(living).unwrap();
            ledger
                .step(m.facility, 5, x.available_at, ActionV1::Observe(x))
                .unwrap();
            assert_eq!(
                ledger.step(m.facility, 5, x.available_at, ActionV1::Observe(x)),
                Err(R::Stale)
            );
            let book = &ledger.replay.book;
            let period = book.guidance_period(x.available_at);
            let blocked = book.exposure().guidance.unwrap().budget == 0;
            assert_eq!(
                period,
                if blocked {
                    Err(R::Limit)
                } else {
                    Ok(x.quarter + 1)
                }
            );
            active.push(blocked);
        }

        let off = BrakeStateV1 {
            inflation: false,
            loss: false,
        };
        let quota = |x: ObservationV1| policy.quota(1, m.starts, off, None, Some(&x)).unwrap();
        let mut x = vintage(&m, 0);
        x.trailing = amount(g, "trailing");
        // In this run neither annual bound binds, so the path is observable
        // directly in the quota without reproducing the formula here.
        let path = quota(x).annual;
        assert!(path > 0 && path < x.trailing);
        let gaps: Vec<i32> = norito::json::from_value(g["gap_bp"].clone()).unwrap();
        let market: Vec<_> = gaps
            .into_iter()
            .map(|gap_bp| quota(ObservationV1 { gap_bp, ..x }).market_bp)
            .collect();
        x.realizable = amount(g, "reserve");
        x.required = amount(g, "required");
        let coverage = quota(x).coverage_bp;
        json!({
            "path_before_clamp": path,
            "brake_active": active,
            "xor_factor_bp": market,
            "coverage_factor_bp": coverage
        })
    });
}

fn restore_book(book: &Book) -> Book {
    let restored: Book = decode(&encode(book).unwrap()).unwrap();
    assert_eq!(&restored, book);
    restored.validate().unwrap();
    restored
}

// Zero means that no positive request succeeded. Other refusal reasons
// (stale evidence, a bad schedule, a different producer) fail the test.
fn available(book: &Book, c: &CommitmentV1, h: u64, bound: u64, loss_bp: u64) -> u64 {
    let attempt = |n| {
        let mut copy = book.clone();
        let mut probe = c.clone();
        probe.principal = n;
        probe.schedule[0].amount = n;
        let locked = guidance::mul_ceil(n, loss_bp, BASIS).unwrap();
        let result = copy.reserve(&book.terms, &probe, locked, h);
        if result.is_err() {
            assert_eq!(&copy, book);
        }
        result
    };
    let (mut low, mut high) = (0, bound + 1);
    assert_eq!(attempt(high), Err(R::Limit));
    while high - low > 1 {
        let mid = low + (high - low) / 2;
        match attempt(mid) {
            Ok(()) => low = mid,
            Err(R::Limit) => high = mid,
            Err(other) => panic!("unexpected reservation refusal: {other:?}"),
        }
    }
    low
}

#[test]
fn g02_precommitted_releases_and_new_room_after_restore() {
    case("G02", |g| {
        let budgets = amounts(g, "budgets_xor");
        let draws = amounts(g, "committed_due_xor");
        assert_eq!(budgets.len(), draws.len());
        // Set the target once using the opening observation, then vary
        // trailing output at each close to reproduce the supplied budgets.
        let mut m = productive();
        m.path.as_mut().unwrap().target = observation(&m).trailing + 4 * budgets[0];
        let mut c = order(&m);
        c.own = 0;
        c.deposits.clear();
        c.dealer = 0;
        c.principal = draws.iter().sum();
        let mut claims = c.schedule.iter_mut();
        for (i, &due) in draws.iter().enumerate().filter(|(_, due)| **due > 0) {
            let claim = claims.next().unwrap();
            claim.amount = due;
            claim.earliest = vintage(&m, u64::try_from(i).unwrap()).available_at + 20;
            claim.deadline = claim.earliest + 10;
        }
        assert!(claims.next().is_none());
        c.title_until = c.schedule.last().unwrap().deadline;
        c.due = c.title_until + m.limits.period;

        // A hard dated cap one unit below a promised draw prevents the
        // entire schedule from being reserved even with ample flat guidance.
        let mut strict = m.clone();
        strict.limits.period_issue = draws.iter().max().unwrap() - 1;
        let mut limited = Ledger::new(&strict, &[]);
        let mut proposal = c.clone();
        proposal.mandate = strict.id().unwrap();
        limited.subscribe(&[(&proposal, 0)]);
        let before = limited.replay.book.clone();
        assert_eq!(
            limited.step(proposal.order, 1, 20, ActionV1::Reserve),
            Err(R::Limit)
        );
        assert_eq!(limited.replay.book, before);

        let mut ledger = Ledger::new(&m, &[]);
        ledger.subscribe(&[(&c, 0)]);
        ledger.step(c.order, 1, 20, ActionV1::Reserve).unwrap();
        ledger.step(c.order, 1, 21, ActionV1::Start).unwrap();
        let mut carry = Vec::new();
        let mut rooms = Vec::new();
        let mut claim = 0;
        for (i, &due) in draws.iter().enumerate() {
            let quarter = u64::try_from(i).unwrap();
            let start = vintage(&m, quarter).available_at;
            assert_eq!(
                ledger.replay.book.exposure().guidance.unwrap().budget,
                budgets[i]
            );
            if due > 0 {
                let prior = ledger.replay.book.totals.issued;
                let paid = ledger.release(&c, claim);
                assert_eq!(paid.issued, prior + due);
                assert_eq!(ledger.balances[&c.supplier], paid.issued);
                claim += 1;
            }
            let mut next = one_draw(&m, 170, 1);
            next.dealer = 0;
            next.quote_until = start + 15;
            next.title_until = start + 50;
            next.due = start + 90;
            next.schedule[0].earliest = start + 30;
            next.schedule[0].deadline = next.title_until;
            rooms.push(available(
                &ledger.replay.book,
                &next,
                start + 25,
                budgets[i],
                0,
            ));
            ledger.replay.book = restore_book(&ledger.replay.book);
            if ledger.replay.book.exposure().guidance.unwrap().carry > 0 {
                // The first draw can be delayed. Waiting on paper cannot
                // consume the carry while this order is being approved.
                next.title_until += m.limits.period;
                next.due += m.limits.period;
                next.schedule[0].earliest += m.limits.period;
                next.schedule[0].deadline += m.limits.period;
                assert_eq!(
                    available(&ledger.replay.book, &next, start + 25, budgets[i], 0),
                    rooms[i],
                );
            }
            // The terminal observation closes the final quarter only.
            let mut x = vintage(&m, quarter + 1);
            x.trailing = m.path.unwrap().target - 4 * budgets.get(i + 1).copied().unwrap_or(0);
            ledger
                .step(m.facility, 5, x.available_at, ActionV1::Observe(x))
                .unwrap();
            carry.push(ledger.replay.book.exposure().guidance.unwrap().carry);
        }
        let totals = ledger.replay.book.totals;
        assert_eq!((totals.issued, totals.reserved_issue), (c.principal, 0));
        json!({"overshoot_xor": carry, "room_before_new_approvals_xor": rooms})
    });
}

fn applications(g: &Value, backed: u64) -> (MandateV1, PaidBatchV1, Vec<CommitmentV1>) {
    let mut m = productive();
    let policy = ClearingPolicyV1 {
        deadline: m.starts,
        expires_at: 30,
        backed,
        own_bp: 2000,
        first_loss_bp: 1000,
        funded_bp: 8000,
        sector: [33; 32],
    };
    m.rules.priority = digest(&policy).unwrap();
    let mut batch = PaidBatchV1 {
        mandate: m.id().unwrap(),
        policy,
        applications: Vec::new(),
    };
    let purposes: Vec<String> = norito::json::from_value(g["purposes"].clone()).unwrap();
    let requests = amounts(g, "requests_xor");
    assert_eq!(requests.len(), purposes.len());
    let mut orders = Vec::new();
    for (i, requested) in requests.into_iter().enumerate() {
        let mut c = one_draw(&m, 140 + 3 * u8::try_from(i).unwrap(), requested);
        c.dealer = 0;
        let own = requested.div_ceil(4);
        batch.applications.push(PaidApplicationV1 {
            order: c.order,
            receipt: c.title,
            producer: digest(&c.producer).unwrap(),
            sector: policy.sector,
            requested,
            priority: match purposes[i].as_str() {
                "running" => PriorityV1::Running,
                "plant" => PriorityV1::Plant,
                other => panic!("unknown purpose: {other}"),
            },
            cost: PaidCostV1 {
                paid: requested + own,
                sponsored: 0,
                own,
                funded: 0,
                first_loss: guidance::mul_ceil(requested, policy.first_loss_bp, BASIS).unwrap(),
                purpose: CostPurposeV1::Production,
            },
        });
        orders.push(c);
    }
    (m, batch, orders)
}

fn sealed_grants(g: &Value, backed: u64) -> Vec<u64> {
    let (m, batch, mut orders) = applications(g, backed);
    let cover = batch.applications.iter().map(|r| r.cost.first_loss).sum();
    let mut ledger = Ledger::new(&m, &[(11, cover)]);
    let before = ledger.replay.book.clone();
    let seal = ActionV1::SealClearing(batch.clone());
    assert_eq!(
        ledger.step(m.facility, 1, 11, seal.clone()),
        Err(R::Unauthorized)
    );
    assert_eq!(
        ledger.step(m.facility, 3, 10, seal.clone()),
        Err(R::Pending)
    );
    assert_eq!(ledger.replay.book, before);
    assert_eq!(ledger.replay.origins[&batch.mandate].clearing, None);

    // Neither sponsor-paid plant nor existing-asset transfers can consume
    // even the first unit of otherwise available backing.
    let mut excluded = batch.clone();
    for row in &mut excluded.applications {
        if row.priority == PriorityV1::Plant {
            row.cost.sponsored = row.cost.paid;
            row.cost.own = 0;
        } else {
            row.cost.purpose = CostPurposeV1::ExistingAsset;
        }
    }
    let mut blocked = Ledger::new(&m, &[]);
    let replacement = ActionV1::SealClearing(excluded);
    blocked
        .step(m.facility, 3, 11, replacement.clone())
        .unwrap();
    for c in &orders {
        let mut probe = c.clone();
        probe.principal = 1;
        probe.schedule[0].amount = 1;
        assert_eq!(
            blocked.step(c.order, 6, 11, ActionV1::Apply(probe)),
            Err(R::Limit)
        );
    }
    let rejected = &blocked.replay.origins[&batch.mandate];
    assert_eq!(rejected.outcomes, reads::ApplicationOutcomesV1::default());
    let count = u64::try_from(orders.len()).unwrap();
    assert_eq!(
        rejected.clearing,
        Some(reads::ClearingOutcomesV1 {
            sealed_at: 11,
            expires_at: batch.policy.expires_at,
            zero_fill: count,
            positive: 0,
        })
    );

    ledger.step(m.facility, 3, 11, seal).unwrap();
    ledger.replay.book = restore_book(&ledger.replay.book);
    assert_eq!(
        ledger.step(m.facility, 3, 11, replacement),
        Err(R::Duplicate)
    );
    assert_eq!(ledger.replay.book.totals, before.totals);
    let loss_bp = batch.policy.first_loss_bp;
    for c in &mut orders {
        let fill = available(&ledger.replay.book, c, 20, c.principal, loss_bp);
        if fill < c.principal {
            assert_eq!(
                ledger.step(c.order, 6, 11, ActionV1::Apply(c.clone())),
                Err(R::Limit)
            );
        }
        c.principal = fill;
        c.schedule[0].amount = fill;
    }
    let approved: Vec<_> = orders
        .iter()
        .filter(|c| c.principal > 0)
        .map(|c| (c, guidance::mul_ceil(c.principal, loss_bp, BASIS).unwrap()))
        .collect();
    ledger.subscribe(&approved);
    let filed = &ledger.replay.origins[&batch.mandate];
    let positive = u64::try_from(approved.len()).unwrap();
    assert_eq!(filed.outcomes.filed, positive);
    let intake = filed.clearing.unwrap();
    assert_eq!(
        (intake.zero_fill, intake.positive),
        (count - positive, positive)
    );
    for &(c, _) in &approved {
        ledger.step(c.order, 1, 20, ActionV1::Reserve).unwrap();
    }
    let total = orders.iter().map(|c| c.principal).sum::<u64>();
    assert_eq!(ledger.replay.book.totals.reserved_issue, total);
    assert!(total <= backed);
    assert_eq!(ledger.replay.book.totals.issued, 0);
    for &(c, _) in &approved {
        ledger.step(c.order, 1, 21, ActionV1::Start).unwrap();
    }
    let mut grants = Vec::new();
    for c in &orders {
        let before = ledger.replay.book.totals.issued;
        if c.principal > 0 {
            assert_eq!(ledger.release(c, 0).issued, before + c.principal);
            assert!(!ledger.balances.contains_key(&c.supplier));
        }
        grants.push(ledger.replay.book.totals.issued - before);
    }
    assert_eq!(
        ledger.balances.get(&actor(6)).copied().unwrap_or_default(),
        total
    );
    grants
}

// The 50-unit G03 case gives two partial awards and one zero fill. File
// only one award, then withdraw it. The second award expires unfiled.
fn partial_awards_after_handoff(g: &Value) {
    use state_execution::{dispatch, fixture};

    let (_, mut batch, orders) = applications(g, 50);
    let mut terms = sample_mandate();
    terms.rules.priority = digest(&batch.policy).unwrap();
    let (state, m) = fixture(terms, Mintable::Not);
    let id = m.id().unwrap();
    batch.mandate = id;
    let mut c = orders[0].clone();
    c.mandate = id;
    c.currency = m.currency.clone();
    c.principal = 30;
    c.schedule[0].amount = c.principal;
    let steps = [
        (1, m.facility, 0, ActionV1::FundAdministration),
        (3, m.facility, 1, ActionV1::SealClearing(batch)),
        (6, c.order, 0, ActionV1::Apply(c.clone())),
        (6, c.order, 1, ActionV1::Decline),
    ];
    for (i, (signer, business, prior, action)) in steps.into_iter().enumerate() {
        let op = OperationV1 {
            facility: m.facility,
            mandate: id,
            business,
            operation: [u8::try_from(i + 1).unwrap(); 32],
            prior,
            action,
        };
        dispatch(&state, 10 + u64::try_from(i).unwrap(), &actor(signer), &op).unwrap();
    }

    let mut replay = journal::Replay::new(&m, 9).unwrap();
    let view = state.view();
    let world = view.world();
    let stored = mandate_summary(world, id).unwrap().unwrap();
    for position in 1..=4 {
        let key = entry_key(m.facility, position);
        let entry: Entry = decode(world.economic_records().get(&key).unwrap()).unwrap();
        let result = receipt(world, entry.request.operation).unwrap().unwrap();
        replay
            .verify(world, state.network_id_ref(), &m, &entry, &result)
            .unwrap();
    }
    assert_eq!(replay.origins[&id], stored);
    assert_eq!(stored.outcomes.filed, 1);
    assert_eq!(stored.outcomes.withdrawn, 1);
    assert_eq!(
        stored.clearing,
        Some(reads::ClearingOutcomesV1 {
            sealed_at: 11,
            expires_at: 30,
            zero_fill: 1,
            positive: 2,
        })
    );
    let (next, auth) = change(&m, EconomicActionV1::Amend, 14);
    replay.advance(&next, &auth).unwrap();
    assert_eq!(replay.origins[&id], stored);
    assert_eq!(replay.origins[&auth.mandate].clearing, None);
    for (height, expected) in [(29, None), (30, Some(1)), (31, Some(1))] {
        let report = reads::MandateReadV1::project(
            *state.network_id_ref(),
            height,
            id,
            Some(replay.origins[&id].clone()),
        )
        .unwrap();
        assert_eq!(report.unfiled_at_expiry(), expected);
    }
}

#[test]
fn g03_certified_reimbursements_by_priority_and_backing() {
    case("G03", |g| {
        partial_awards_after_handoff(g);
        let grants: Vec<_> = amounts(g, "backed_capacity_xor")
            .into_iter()
            .map(|backed| sealed_grants(g, backed))
            .collect();
        json!({"grants_xor": grants})
    });
}
