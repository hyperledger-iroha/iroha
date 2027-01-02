//! Payouts retained under account receiving limits, through discharge and replay.
use super::*;
use crate::runtime::obligations::{Step, step};

mod advance;
mod enrolled;
mod plant;
mod policy;
mod productive;
mod succession;
mod uid;

// The fixture has no enacted authorization. Replay its monetary journal and
// reconcile claims independently, leaving the startup authority gate intact.
pub(super) fn check_replay(state: &State, m: &MandateV1) {
    assert!(replay_prefix(state, m));
}

fn replay_prefix(state: &State, m: &MandateV1) -> bool {
    let view = state.view();
    let world = view.world();
    let book = read::<Book>(world, "book", m.facility).unwrap().unwrap();
    let mut replay = journal::Replay::new(m, 9).unwrap();
    let mut withheld = false;
    let mut height = 9;
    for i in 1..=book.entries {
        let entry: Entry = decode(
            world
                .economic_records()
                .get(&entry_key(m.facility, i))
                .unwrap(),
        )
        .unwrap();
        let result = receipt(world, entry.request.operation).unwrap().unwrap();
        height = result.height;
        for (j, leg) in entry.cash.iter().enumerate() {
            if let Cash::Reserved(owner, amount) = leg {
                withheld = true;
                for wrong in [
                    Cash::Reserved(actor(12), *amount),
                    Cash::Reserved(owner.clone(), amount + 1),
                ] {
                    let mut tampered = entry.clone();
                    tampered.cash[j] = wrong;
                    assert!(
                        replay
                            .verify(world, state.network_id_ref(), m, &tampered, &result)
                            .is_err()
                    );
                }
            }
        }
        if let ActionV1::ClaimReserved(n) = entry.request.action {
            assert_eq!(entry.cash, [Cash::Pay(entry.signer.clone(), n)]);
            let mut redirected = entry.clone();
            redirected.signer = actor(12);
            assert!(
                replay
                    .verify(world, state.network_id_ref(), m, &redirected, &result)
                    .is_err()
            );
        }
        replay
            .verify(world, state.network_id_ref(), m, &entry, &result)
            .unwrap();
        let mut accounts = restore::Reconciliation::default();
        for loan in replay.loans.values() {
            accounts.include(loan, m).unwrap();
        }
        accounts.check(&replay.book).unwrap();
    }
    for (id, loan) in &replay.loans {
        assert_eq!(
            read::<Loan>(world, "order", *id).unwrap().as_ref(),
            Some(loan)
        );
    }
    assert_eq!(replay.book, book);
    let id = m.id().unwrap();
    assert_eq!(
        mandate_summary(world, id).unwrap().as_ref(),
        replay.origins.get(&id)
    );
    for (owner, payout) in &replay.payouts {
        let key = payout::payout_id(m.facility, owner).unwrap();
        assert_eq!(
            read::<payout::Payout>(world, "payout", key)
                .unwrap()
                .as_ref(),
            Some(payout)
        );
    }
    assert_eq!(
        world
            .economic_records()
            .iter()
            .filter(|(k, _)| k.starts_with("payout/"))
            .count(),
        replay.payouts.len()
    );
    assert_eq!(
        validate_restore(world, state.network_id_ref(), height, Some(height * 1_000)),
        Err("economic State reconciliation failed (Unauthorized)".to_owned())
    );
    withheld
}

fn check_provider(state: &State, m: &MandateV1, h: u64, paid: u64, revision: u64) {
    let mut block = at(state, h);
    let tx = block.transaction();
    let world = &*tx.world;
    let provider = actor(11);
    let remaining = 1_040 - paid;
    let (_, _, t, current, exposure) = summary(world, m.facility).unwrap().unwrap();
    assert_eq!(current, revision);
    assert_eq!((t.administration, exposure.live_orders), (0, 0));
    assert_eq!((t.custody, t.reserved_payouts), (remaining, remaining));
    assert_eq!((t.returned, t.fees, t.outstanding), (800, 40, 0));
    assert_eq!(claimable(world, m.facility, &provider), Ok(remaining));
    assert_eq!(retained_account(&tx.world, &provider), remaining != 0);
    assert_eq!(has_live(&tx.world), remaining != 0);
    let assets = std::collections::BTreeSet::from([m.currency.asset.clone()]);
    assert_eq!(retains_asset(world, &assets), remaining != 0);
    check_balances(
        world,
        m,
        &BTreeMap::from([(actor(1), 180), (actor(8), 1_200), (provider, paid)]),
        t,
    );
}

pub(super) fn claim_after_sunset(state: &State, m: &MandateV1) {
    let h = m.expires + 1;
    let close = facility_op(m, 204, 1, ActionV1::CloseAdministration);
    dispatch(state, h, &actor(12), &close).unwrap();
    check_provider(state, m, h, 0, 2);
    check_replay(state, m);
    let provider = actor(11);
    let claim = |id, prior, n| facility_op(m, id, prior, ActionV1::ClaimReserved(n));
    let short = claim(205, 2, 17);
    {
        let input: InstructionBox = ExecuteEconomicOperationV1::new(&short).unwrap().into();
        let mut block = at(state, h);
        let tx = block.transaction();
        assert_eq!(step(&input, &tx.world), Some(Step::Complete));
    }
    // Only the facility revision and current terms govern the claim.
    let mut wrong_terms = short.clone();
    wrong_terms.mandate = [99; 32];
    for (who, op, reason) in [
        (11, claim(205, 2, 0), R::InvalidTerms),
        (11, claim(205, 2, 1_041), R::Limit),
        (12, short.clone(), R::Limit),
        (11, claim(205, 1, 17), R::Stale),
        (11, wrong_terms, R::Stale),
    ] {
        assert_eq!(dispatch(state, h, &actor(who), &op), Err(refusal(reason)));
    }
    // A blocked claim must not turn into another reservation or consume the ID.
    assert!(dispatch(state, h, &provider, &short).is_err());
    limit_holding(state, h + 1, m, 11, Some(17));
    assert!(dispatch(state, h + 1, &provider, &claim(205, 2, 18)).is_err());
    assert!(
        receipt(state.view().world(), short.operation)
            .unwrap()
            .is_none()
    );
    check_provider(state, m, h + 1, 0, 2);
    dispatch(state, h + 1, &provider, &short).unwrap();
    assert_eq!(
        dispatch(state, h + 1, &provider, &short),
        Err(refusal(R::Duplicate))
    );
    assert!(dispatch(state, h + 1, &provider, &claim(206, 3, 1)).is_err());
    check_provider(state, m, h + 1, 17, 3);
    limit_holding(state, h + 2, m, 11, None);
    dispatch(state, h + 2, &provider, &claim(206, 3, 1_023)).unwrap();
    check_provider(state, m, h + 2, 1_040, 4);
    assert_eq!(
        dispatch(state, h + 2, &provider, &claim(207, 4, 1)),
        Err(refusal(R::Limit))
    );
    check_replay(state, m);
}

#[test]
fn protection_refund_respects_room_consumed_by_the_same_repayment() {
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let mut pilot = Pilot::boats(m.clone());
    pilot.release_all();
    pilot.step(7, 60, ActionV1::Repay(300)).unwrap();
    pilot.step(7, 61, ActionV1::Repay(500)).unwrap();
    let (payer, h, finish) = replay_to_last(&state, &m, &pilot);
    // The two incoming legs would each fit alone. Only the principal fits first.
    limit_holding(&state, h, &m, 11, Some(800));
    dispatch(&state, h, &payer, &finish).unwrap();
    {
        let view = state.view();
        let world = view.world();
        let b = read::<Book>(world, "book", m.facility).unwrap().unwrap();
        let entry: Entry = decode(
            world
                .economic_records()
                .get(&entry_key(m.facility, b.entries))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            entry.cash,
            [
                Cash::Lock(500),
                Cash::Pay(actor(11), 500),
                Cash::Reserved(actor(11), 200)
            ]
        );
        assert_eq!(claimable(world, m.facility, &actor(11)), Ok(200));
        assert_eq!((b.totals.custody, b.totals.reserved_payouts), (380, 200));
        check_balances(
            world,
            &m,
            &BTreeMap::from([(actor(7), 40), (actor(8), 1_200), (actor(11), 800)]),
            b.totals,
        );
    }
    check_replay(&state, &m);
}

#[test]
fn disabling_incoming_transfers_keeps_the_administrators_refund_in_custody() {
    use iroha_data_model::{asset::AssetTransferAvailability, isi::SetAssetTransferAvailability};
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let fund = facility_op(&m, 200, 0, ActionV1::FundAdministration);
    dispatch(&state, 10, &m.manager, &fund).unwrap();
    let availability = |height, prior, incoming| {
        let mut block = at(&state, height);
        let mut tx = block.transaction_for_callback_testing();
        SetAssetTransferAvailability::new(
            m.manager.clone(),
            m.currency.asset.clone(),
            prior,
            incoming,
            AssetTransferAvailability::Enabled,
            None,
        )
        .execute(&actor(10), &mut tx)
        .unwrap();
        tx.apply();
        block.commit_world_overlay_for_testing().unwrap();
    };
    let h = m.expires + 1;
    availability(h, 0, AssetTransferAvailability::Disabled);
    let close = facility_op(&m, 201, 1, ActionV1::CloseAdministration);
    dispatch(&state, h, &actor(12), &close).unwrap();
    let claim = facility_op(&m, 202, 2, ActionV1::ClaimReserved(180));
    assert!(dispatch(&state, h, &m.manager, &claim).is_err());
    {
        let view = state.view();
        let world = view.world();
        assert_eq!(claimable(world, m.facility, &m.manager), Ok(180));
        let t = summary(world, m.facility).unwrap().unwrap().2;
        assert_eq!(
            (t.administration, t.custody, t.reserved_payouts),
            (0, 180, 180)
        );
        let mut locked = opening();
        locked.remove(&m.manager);
        check_balances(world, &m, &locked, t);
    }
    availability(h + 1, 1, AssetTransferAvailability::Enabled);
    dispatch(&state, h + 1, &m.manager, &claim).unwrap();
    check_replay(&state, &m);
    let view = state.view();
    assert_eq!(claimable(view.world(), m.facility, &m.manager), Ok(0));
    let t = receipt(view.world(), claim.operation)
        .unwrap()
        .unwrap()
        .totals;
    assert_eq!(t, TotalsV1::default());
    check_balances(view.world(), &m, &opening(), t);
}
