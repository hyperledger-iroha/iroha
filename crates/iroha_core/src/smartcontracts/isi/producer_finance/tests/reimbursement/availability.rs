//! The policy key survives handoff. The receipt index spans all books.
use super::*;
use crate::state::State;
use iroha_data_model::isi::InstructionBox;
use state_execution::{at, dispatch, fixture, replay_to_last};
use std::collections::BTreeSet;

#[test]
fn g03_replay_keeps_used_policies_across_amendments() {
    let mut original = sample_mandate();
    let (_, mut awards) = batch(&mut original);
    let world = crate::state::World::default();
    let network = iroha_data_model::NetworkId::from_genesis_hash(
        iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed(original.root)),
    );
    let mut replay = journal::Replay::new(&original, 9).unwrap();
    let verify = |r: &mut journal::Replay, h: u8, who: u8, action| {
        let m = r.book.terms.clone();
        let signer = actor(who);
        let request = OperationV1 {
            facility: m.facility,
            mandate: m.id().unwrap(),
            business: m.facility,
            operation: [h; 32],
            prior: r.book.revision,
            action,
        };
        // Rebuild a matching receipt independently of the journal's history.
        let applied = apply_entry(
            &mut r.book.clone(),
            &m,
            &signer,
            &request,
            None,
            u64::from(h),
            journal::CivicStep::default(),
        )
        .unwrap();
        let entry = Entry {
            active: request.mandate,
            signer,
            request,
            cash: applied.cash,
            observation: None,
        };
        r.verify(&world.view(), &network, &m, &entry, &applied.receipt)
    };
    verify(&mut replay, 10, 1, ActionV1::FundAdministration).unwrap();
    verify(&mut replay, 11, 3, ActionV1::SealClearing(awards.clone())).unwrap();

    // A different, valid seal intervenes. Looking only at the most recent
    // batch or the current mandate digest would admit the first policy twice.
    let (mut another, mut amend) = change(&original, EconomicActionV1::Amend, 12);
    let mut replacement = awards.clone();
    replacement.policy.expires_at += 1;
    another.rules.priority = digest(&replacement.policy).unwrap();
    replacement.mandate = another.id().unwrap();
    amend.mandate = replacement.mandate;
    replay.advance(&another, &amend).unwrap();
    verify(&mut replay, 12, 1, ActionV1::FundAdministration).unwrap();
    verify(&mut replay, 13, 3, ActionV1::SealClearing(replacement)).unwrap();

    let (mut back, mut revert) = change(&another, EconomicActionV1::Amend, 14);
    back.rules.priority = original.rules.priority;
    awards.mandate = back.id().unwrap();
    revert.mandate = awards.mandate;
    replay.advance(&back, &revert).unwrap();
    verify(&mut replay, 14, 1, ActionV1::FundAdministration).unwrap();
    let before = replay.book.clone();
    let origins = replay.origins.clone();
    assert_eq!(
        verify(&mut replay, 15, 3, ActionV1::SealClearing(awards)),
        Err(R::Duplicate)
    );
    assert_eq!(replay.book, before);
    assert_eq!(replay.origins, origins);
}

// Keep the two committed block overlays out of the replay frame. In a
// debug build each block and transaction needs its own stack storage.
fn seed_second_book(state: &State, terms: &MandateV1, mandate: Id) {
    // As in fixture(), seed only the pre-chain component rows. No
    // parliamentary authorization is supplied or installed by this test.
    let mut block = at(state, 18);
    let mut tx = block.transaction();
    for (name, value) in [
        (key("terms", mandate), encode(terms).unwrap()),
        (
            key("origin", mandate),
            encode(&reads::MandateSummaryV1::new(terms).unwrap()).unwrap(),
        ),
        (
            key("book", terms.facility),
            encode(&Book::new(terms).unwrap()).unwrap(),
        ),
        (
            key("custody", digest(&terms.custody()).unwrap()),
            encode(&terms.facility).unwrap(),
        ),
    ] {
        tx.world.economic_records.insert(name, value);
    }
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
}

fn dispatch_pair(state: &State, height: u64, pair: [(AccountId, OperationV1); 2]) {
    // The second instruction must observe the first's provisional cursor.
    let mut block = at(state, height);
    let mut tx = block.transaction_for_callback_testing();
    for (signer, request) in pair {
        let instruction: InstructionBox = ExecuteEconomicOperationV1::new(&request).unwrap().into();
        instruction.execute(&signer, &mut tx).unwrap();
    }
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
}

#[test]
fn g03_restore_checks_the_same_height_order_of_holds_releases_and_seals() {
    for release_first in [false, true] {
        let (state, a) = fixture(sample_mandate(), Mintable::Not);
        let mut pilot = Pilot::boats(a.clone());
        pilot.select();
        let (provider, h, subscribe) = replay_to_last(&state, &a, &pilot);
        let mut b = a.clone();
        b.facility = [91; 32];
        b.manager = actor(7);
        let (_, mut awards) = batch(&mut b);
        awards.policy.expires_at = 40;
        b.rules.priority = digest(&awards.policy).unwrap();
        awards.mandate = b.id().unwrap();
        let candidate = awards.applications[0].order;
        assert_eq!(awards.applications[0].receipt, pilot.loan.c.title);
        seed_second_book(&state, &b, awards.mandate);
        let fund = OperationV1 {
            facility: b.facility,
            mandate: awards.mandate,
            business: b.facility,
            operation: [220; 32],
            prior: 0,
            action: ActionV1::FundAdministration,
        };
        dispatch(&state, 18, &b.manager, &fund).unwrap();
        let seal = OperationV1 {
            operation: [221; 32],
            prior: 1,
            action: ActionV1::SealClearing(awards),
            ..fund
        };
        let (height, pair) = if release_first {
            dispatch(&state, h, &provider, &subscribe).unwrap();
            assert_eq!(
                dispatch(&state, 30, &b.auditor, &seal),
                Err(refusal(R::Conflict))
            );
            let expire = OperationV1 {
                operation: [222; 32],
                prior: subscribe.prior + 1,
                action: ActionV1::Expire,
                ..subscribe
            };
            (30, [(actor(8), expire), (b.auditor.clone(), seal)])
        } else {
            (h, [(b.auditor.clone(), seal), (provider, subscribe)])
        };
        dispatch_pair(&state, height, pair);
        let mut block = at(&state, height + 1);
        let mut tx = block.transaction();
        let world = &*tx.world;
        let mut seen = BTreeSet::new();
        let mut count = 0;
        for m in [&b, &a] {
            let mut r = journal::Replay::new(m, 9).unwrap();
            let book = read::<Book>(world, "book", m.facility).unwrap().unwrap();
            for n in 1..=book.entries {
                let name = entry_key(m.facility, n);
                let entry: Entry = decode(world.economic_records().get(&name).unwrap()).unwrap();
                let row = receipt(world, entry.request.operation).unwrap().unwrap();
                r.verify(world, state.network_id_ref(), m, &entry, &row)
                    .unwrap();
                seen.insert(name);
                count += u64::from(journal::touches_availability(&entry.request.action));
            }
            assert_eq!(r.book, book);
        }
        assert_eq!(count, if release_first { 4 } else { 3 });
        let mut grants = BTreeMap::from([(a.facility, 9), (b.facility, 9)]);
        restore::check_availability(world, &grants, count, &mut seen.clone()).unwrap();
        // A book activated after the seal cannot retroactively occupy its
        // order ID. Activation at block start precedes all transactions.
        grants.insert(candidate, height + 1);
        restore::check_availability(world, &grants, count, &mut seen.clone()).unwrap();
        grants.insert(candidate, height);
        assert_eq!(
            restore::check_availability(world, &grants, count, &mut seen.clone()),
            Err(R::Duplicate)
        );
        grants.remove(&candidate);
        assert_eq!(
            restore::check_availability(world, &grants, count - 1, &mut seen.clone()),
            Err(R::Evidence)
        );
        let first = journal::availability_key(count - 1);
        let second = journal::availability_key(count);
        let left = world.economic_records().get(&first).unwrap().clone();
        let right = world.economic_records().get(&second).unwrap().clone();
        if !release_first {
            // Preserve both facilities' local order but put the later seal
            // before an earlier filing. This must fail the height check.
            let start = journal::availability_key(1);
            let filed = world.economic_records().get(&start).unwrap().clone();
            tx.world
                .economic_records
                .insert(start.clone(), left.clone());
            tx.world
                .economic_records
                .insert(first.clone(), filed.clone());
            assert_eq!(
                restore::check_availability(&*tx.world, &grants, count, &mut seen.clone()),
                Err(R::Evidence)
            );
            tx.world.economic_records.insert(start, filed);
        }
        // Keep both authenticated journals, receipts and final holdings
        // unchanged. Swap only the final two global positions at this height.
        tx.world.economic_records.insert(first.clone(), right);
        tx.world
            .economic_records
            .insert(second.clone(), left.clone());
        assert_eq!(
            restore::check_availability(&*tx.world, &grants, count, &mut seen.clone()),
            Err(R::Conflict)
        );
        tx.world.economic_records.insert(first, left);
        assert_eq!(
            restore::check_availability(&*tx.world, &grants, count, &mut seen),
            Err(R::Evidence)
        );
    }
}

#[test]
fn g03_only_title_bearing_settlements_enter_the_shared_order() {
    use guidance::SettlementChangeV1::*;
    assert!(journal::touches_availability(&outside(
        40,
        pledge(70, 60, 6400)
    )));
    assert!(journal::touches_availability(&outside(
        43,
        RegisterParts {
            title: [72; 32],
            assigned: false
        }
    )));
    assert!(!journal::touches_availability(&outside(
        44,
        AcceptParts { title: [72; 32] }
    )));
    assert!(!journal::touches_availability(&outside(
        41,
        Consent { terms: [51; 32] }
    )));
    assert!(!journal::touches_availability(&outside(42, Cancel)));
}

#[test]
fn g03_availability_cursor_cannot_advance_on_rollback_or_overflow() {
    let (state, m) = fixture(sample_mandate(), Mintable::Not);
    let c = order(&m);
    let op = OperationV1 {
        facility: m.facility,
        business: c.order,
        mandate: c.mandate,
        operation: [13; 32],
        prior: 0,
        action: ActionV1::Apply(c),
    };
    let mut block = at(&state, 11);
    {
        let mut tx = block.transaction();
        let mut writes = Vec::new();
        journal::stage_availability(&tx.world, &op, 2, &mut writes).unwrap();
        assert_eq!(writes.len(), 2);
        for (name, row) in writes {
            tx.world.economic_records.insert(name, row);
        }
        assert!(
            tx.world
                .economic_records
                .get(&journal::availability_key(1))
                .is_some()
        );
        // Leave this transaction unapplied.
    }
    let mut tx = block.transaction();
    let cursor = journal::AVAILABILITY_COUNT.to_owned();
    let first = journal::availability_key(1);
    assert!(tx.world.economic_records.get(&cursor).is_none());
    assert!(tx.world.economic_records.get(&first).is_none());
    let mut writes = Vec::new();
    tx.world
        .economic_records
        .insert(first, encode(&(m.facility, 1_u64)).unwrap());
    assert_eq!(
        journal::stage_availability(&tx.world, &op, 2, &mut writes),
        Err(R::Duplicate)
    );
    assert!(writes.is_empty());
    tx.world
        .economic_records
        .insert(cursor, encode(&u64::MAX).unwrap());
    assert_eq!(
        journal::stage_availability(&tx.world, &op, 2, &mut writes),
        Err(R::Overflow)
    );
    assert!(writes.is_empty());
}
