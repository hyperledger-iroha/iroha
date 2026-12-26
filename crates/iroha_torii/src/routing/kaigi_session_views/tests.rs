//! The query routes answer the same questions for a call in either store.
use super::*;
use crate::kaigi_call_fixture::KaigiCallFixture;
use iroha_crypto::{Algorithm, KeyPair};
use iroha_data_model::{
    isi::kaigi_session::{FundKaigiUsageV1, SetKaigiTariffV1},
    kaigi::KaigiRoomPolicy,
};
use iroha_primitives::numeric::Quantity;
use iroha_test_samples::{ALICE_ID, ALICE_KEYPAIR, BOB_ID, BOB_KEYPAIR, CARPENTER_ID};

/// The call view and the participation of `account`, as the routes give them.
fn answers(
    fixture: &KaigiCallFixture,
    account: &AccountId,
) -> (KaigiCallViewDto, KaigiCallParticipationDto) {
    let view = fixture.state().view();
    let call = StoredKaigiCall::load(view.world(), &fixture.call).unwrap();
    assert!(matches!(call, StoredKaigiCall::Session(_)));
    let now_ms = kaigi_ledger_time_ms(&view).unwrap();
    (
        call.call_view(now_ms),
        call.participation(view.world(), account, now_ms).unwrap(),
    )
}

#[test]
fn a_typed_call_answers_for_its_host_its_members_and_strangers() {
    let mut fixture = KaigiCallFixture::new(|call| call.title = Some("Weekly".to_owned()));
    let host = crate::account_literal::display_literal(&ALICE_ID);

    let (call, own) = answers(&fixture, &ALICE_ID);
    assert_eq!(call.call_id, fixture.call.to_string());
    assert_eq!(call.title.as_deref(), Some("Weekly"));
    assert_eq!(call.host_account_id.as_ref(), Some(&host));
    assert_eq!(
        (call.status.as_str(), call.participant_count),
        ("active", Some(0))
    );
    assert!(own.is_host && own.active && !own.admission_granted);

    let (_, stranger) = answers(&fixture, &BOB_ID);
    assert!(!stranger.active && !stranger.admission_granted);
    assert!(stranger.host_account_id.is_none());

    fixture.join(&ALICE_KEYPAIR, &BOB_ID);
    let (call, invited) = answers(&fixture, &BOB_ID);
    assert_eq!(call.participant_count, Some(0));
    assert!(!invited.active && invited.admission_granted);

    fixture.join(&BOB_KEYPAIR, &BOB_ID);
    let (call, member) = answers(&fixture, &BOB_ID);
    assert_eq!(call.participant_count, Some(1));
    assert!(member.active && !member.admission_granted);
    assert_eq!(member.host_account_id.as_ref(), Some(&host));

    fixture.leave(&ALICE_KEYPAIR, &BOB_ID);
    let (call, evicted) = answers(&fixture, &BOB_ID);
    assert_eq!(call.participant_count, Some(0));
    assert!(!evicted.active && !evicted.admission_granted);
}

#[test]
fn a_member_reads_what_it_needs_to_pay_and_nobody_else_sees_its_deposit() {
    let mut fixture = KaigiCallFixture::new(|call| call.room_policy = KaigiRoomPolicy::Public);
    let (call, _) = answers(&fixture, &BOB_ID);
    let instance = call.instance_hex.clone().expect("a typed call has a run");
    assert!(call.tariff.is_none());

    let tariff = KaigiTariffV1 {
        asset: fixture.asset.clone(),
        price_per_minute: Quantity::from(2_u32),
        claim_window_ms: 600_000,
    };
    let set = SetKaigiTariffV1 {
        call_id: fixture.call.clone(),
        tariff: tariff.clone(),
    };
    fixture.apply(&ALICE_KEYPAIR, set);
    fixture.join(&BOB_KEYPAIR, &BOB_ID);
    let (call, member) = answers(&fixture, &BOB_ID);
    assert_eq!(call.tariff.as_ref(), Some(&tariff));
    assert_eq!(member.instance_hex.as_ref(), Some(&instance));
    assert!(member.deposit.is_none());

    let voucher_pair = KeyPair::try_from_seed(vec![7; 32], Algorithm::Ed25519).unwrap();
    let (_, voucher_key) = voucher_pair.public_key().try_to_bytes().unwrap();
    let voucher_key: [u8; 32] = voucher_key.try_into().unwrap();
    // The member builds its payment from the two answers alone.
    let run: [u8; 32] = hex::decode(&instance).unwrap().try_into().unwrap();
    let fund = FundKaigiUsageV1 {
        call_id: fixture.call.clone(),
        instance: Hash::prehashed(run),
        tariff: call.tariff.unwrap(),
        voucher_key,
        amount: Quantity::from(6_u32),
    };
    fixture.apply(&BOB_KEYPAIR, fund);
    let (_, payer) = answers(&fixture, &BOB_ID);
    let deposit = payer.deposit.as_ref().expect("the payer sees its deposit");
    assert_eq!((deposit.serial, deposit.voucher_key), (0, voucher_key));
    assert_eq!(deposit.funded, Quantity::from(6_u32));
    let text = norito::json::to_string(&payer).unwrap();
    let read: KaigiCallParticipationDto = norito::json::from_str(&text).unwrap();
    assert_eq!(read.deposit, payer.deposit);
    for other in [&*ALICE_ID, &*CARPENTER_ID] {
        let (_, standing) = answers(&fixture, other);
        assert!(standing.deposit.is_none());
        assert_eq!(standing.instance_hex.as_ref(), Some(&instance));
    }
}

#[test]
fn only_the_host_and_live_members_can_signal() {
    let mut fixture = KaigiCallFixture::new(|call| call.room_policy = KaigiRoomPolicy::Public);
    let signers = |fixture: &KaigiCallFixture| {
        let view = fixture.state().view();
        let call = StoredKaigiCall::load(view.world(), &fixture.call).unwrap();
        let roster = call.roster().unwrap();
        assert!(!roster.is_private());
        assert!(!roster.holds(&CARPENTER_ID));
        let signers: Vec<_> = roster.signers().into_iter().cloned().collect();
        assert!(signers.iter().all(|signer| roster.holds(signer)));
        assert_eq!(roster.inspected(), signers.len() - 1);
        signers
    };
    assert_eq!(signers(&fixture), [ALICE_ID.clone()]);
    fixture.join(&BOB_KEYPAIR, &BOB_ID);
    assert_eq!(signers(&fixture), [ALICE_ID.clone(), BOB_ID.clone()]);
    fixture.leave(&BOB_KEYPAIR, &BOB_ID);
    assert_eq!(signers(&fixture), [ALICE_ID.clone()]);
}

#[test]
fn a_private_call_names_neither_its_host_nor_its_size() {
    let mut fixture = KaigiCallFixture::new(|call| call.room_policy = KaigiRoomPolicy::Public);
    fixture.join(&BOB_KEYPAIR, &BOB_ID);
    let view = fixture.state().view();
    let session = KaigiSessionView::find(view.world(), &fixture.call).unwrap();
    // Only the privacy mode differs, so whatever is missing below is missing because of it.
    let mut call = session.call().clone();
    let open = call_view_from_session(&call, None, call.created_at_ms);
    assert!(open.host_account_id.is_some());
    assert_eq!(
        (open.participant_count, open.commitment_count),
        (Some(1), 0)
    );
    call.privacy_mode = KaigiPrivacyMode::ZkRosterV1;
    let private = call_view_from_session(&call, None, call.created_at_ms);
    assert!(private.host_account_id.is_none());
    assert!(private.billing_account_id.is_none());
    assert_eq!(
        (private.participant_count, private.commitment_count),
        (None, 1)
    );
    let text = norito::json::to_string(&private).unwrap();
    for account in [&*ALICE_ID, &*BOB_ID] {
        assert!(!text.contains(&crate::account_literal::display_literal(account)));
    }
}

#[test]
fn a_call_that_ran_out_is_expired_and_a_closed_one_is_ended() {
    let mut fixture = KaigiCallFixture::new(|_| {});
    let at = |call: &KaigiCallV1, ledger_ms| call_view_from_session(call, None, ledger_ms).status;
    let mut call = {
        let view = fixture.state().view();
        KaigiSessionView::find(view.world(), &fixture.call)
            .unwrap()
            .call()
            .clone()
    };
    let facts = KaigiCallFacts::from(&call);
    let (start, expiry) = (call.created_at_ms, call.expires_at_ms());
    assert_eq!(at(&call, expiry - 1), "active");
    assert_eq!(at(&call, expiry), "expired");
    assert!(!facts.was_open_at(start - 1) && facts.was_open_at(start));
    assert!(facts.was_open_at(expiry - 1) && !facts.was_open_at(expiry));

    call.status = KaigiStatus::Ended;
    call.ended_at_ms = Some(start + 5);
    assert_eq!(at(&call, expiry), "ended");
    let facts = KaigiCallFacts::from(&call);
    assert!(facts.was_open_at(start + 5) && !facts.was_open_at(start + 6));

    // A name that no store holds is an error and not an empty call.
    fixture.call.call_name = "absent".parse().unwrap();
    let view = fixture.state().view();
    assert!(StoredKaigiCall::load(view.world(), &fixture.call).is_err());
}
