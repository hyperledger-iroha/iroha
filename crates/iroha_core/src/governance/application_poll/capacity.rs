//! Reservation, deterministic retirement and turnover without history.
use super::*;
use crate::state::{State, World};
use iroha_data_model::block::{BlockHeader, consensus::SumeragiRootScope};
use iroha_test_samples::{ALICE_ID, BOB_ID};

#[test]
fn application_poll_full_capacity_and_bounded_cleanup() {
    let mut world = World::new();
    let parameter =
        crate::runtime::catalog::sccp_testnets_private_payments_polls_tokens_genesis_parameter_v1()
            .unwrap();
    let found = crate::runtime::release_catalog()
        .unwrap()
        .global_foundation(parameter.id())
        .unwrap();
    crate::runtime::ironwood::install_selection_for_test(
        &mut world,
        &found.selection,
        found.definitions.clone(),
    );
    let mut global = world.block();
    global
        .set_parameter_for_testing(crate::sumeragi::lanes::routing::test_support::metadata(
            SumeragiRootScope::Global,
        ))
        .unwrap();
    global.set_parameter_for_testing(test_stamp(22)).unwrap();
    global.commit();
    let state = State::new_for_testing(
        world,
        crate::kura::Kura::blank_kura_for_testing(),
        crate::query::store::LiveQueryStore::start_test(),
    );
    let header =
        |height: u64, time| BlockHeader::new(height.try_into().unwrap(), None, None, time, 0);
    let registration_text = |id: u8, opens: u64| {
        hex::encode(
            [
                &[id; 64][..],
                &opens.to_be_bytes(),
                &(opens + 10).to_be_bytes(),
                &[id; 128],
            ]
            .concat(),
        )
    };
    let mut initial = state.block(header(2, 1));
    let mut tx = initial.try_transaction().unwrap();
    // Fill the last slots, without constructing tens of thousands of unrelated polls.
    set_counter(&mut tx, path("total"), TOTAL_SEATS - DAILY_OWNER as u32 - 1);
    let alice = digest(&[ALICE_ID.id_bytes().as_bytes()]);
    set_counter(&mut tx, account(&alice), ACCOUNT_SEATS - DAILY_OWNER as u32);
    for i in 1..=DAILY_OWNER as u8 {
        tx.direct_application_enrollment = true;
        enroll(&mut tx, &ALICE_ID, &ALICE_ID, &registration_text(i, 10)).unwrap();
    }
    tx.direct_application_enrollment = true;
    assert!(enroll(&mut tx, &ALICE_ID, &ALICE_ID, &registration_text(33, 10)).is_err());
    tx.direct_application_enrollment = true;
    enroll(&mut tx, &BOB_ID, &BOB_ID, &registration_text(33, 10)).unwrap();
    tx.direct_application_enrollment = true;
    assert!(enroll(&mut tx, &BOB_ID, &BOB_ID, &registration_text(34, 10)).is_err());
    assert_eq!(counter(&tx.world, &path("total")), Ok(TOTAL_SEATS));
    tx.apply();
    initial.commit_world_overlay_for_testing().unwrap();
    let at = 10;
    let mut block = state.block(header(3, at));
    let mut tx = block.try_transaction().unwrap();
    assert!(due(&tx.world, at - 1).is_empty());
    let items = due(&tx.world, at);
    assert_eq!(items.len(), RETIRE_PER_BLOCK);
    let ids = items
        .iter()
        .map(|(_, b)| Id::try_from(b.as_slice()).unwrap())
        .collect::<Vec<_>>();
    retire(&mut tx, items).unwrap();
    assert_eq!(
        counter(&tx.world, &path("total")),
        Ok(TOTAL_SEATS - RETIRE_PER_BLOCK as u32)
    );
    for id in ids {
        assert!(tx.world.smart_contract_state.get(&key(&id)).is_none());
        assert!(tx.world.smart_contract_state.get(&result(&id)).is_none());
    }
    assert_eq!(due(&tx.world, at).len(), 1);
    tx.direct_application_enrollment = true;
    assert!(enroll(&mut tx, &BOB_ID, &BOB_ID, &registration_text(1, 10)).is_err());
    // Neither retirement nor the block boundary refunds a daily owner slot.
    tx.direct_application_enrollment = true;
    assert!(
        enroll(
            &mut tx,
            &ALICE_ID,
            &ALICE_ID,
            &registration_text(39, at + 1)
        )
        .is_err()
    );
    assert_eq!(counter(&tx.world, &path("next")), Ok(5));
    // Replace the synthetic global occupancy with the single surviving
    // seat, and really fill the rolling window from independent accounts.
    set_counter(&mut tx, path("total"), 1);
    for n in 5..DAILY_SEATS - 1 {
        let key = iroha_crypto::KeyPair::try_from_seed(
            vec![n as u8; 32],
            iroha_crypto::Algorithm::Ed25519,
        )
        .unwrap();
        let who = AccountId::new(key.public_key().clone());
        tx.direct_application_enrollment = true;
        enroll(&mut tx, &who, &who, &registration_text(n as u8, at + 2)).unwrap();
    }
    tx.direct_application_enrollment = true;
    enroll(&mut tx, &BOB_ID, &BOB_ID, &registration_text(34, at + 1)).unwrap();
    assert_eq!(counter(&tx.world, &path("next")), Ok(0));
    tx.direct_application_enrollment = true;
    assert!(enroll(&mut tx, &BOB_ID, &BOB_ID, &registration_text(35, at + 1)).is_err());
    assert_eq!(counter(&tx.world, &path("next")), Ok(0));
    assert!(next_seat(&tx.world, &alice, DAY).is_err());
    tx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    let mut later = state.block(header(4, DAY + 1));
    let mut tx = later.try_transaction().unwrap();
    tx.direct_application_enrollment = true;
    enroll(
        &mut tx,
        &ALICE_ID,
        &ALICE_ID,
        &registration_text(35, DAY + 2),
    )
    .unwrap();
    assert_eq!(counter(&tx.world, &path("next")), Ok(1));
}
