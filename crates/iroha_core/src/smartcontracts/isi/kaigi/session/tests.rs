//! Behaviour of typed Kaigi calls, from creation to removal.

use super::{
    test_support::{Room, START_MS, account, create, end, join, key, leave, quantity},
    *,
};
use crate::runtime::activate_additions_for_testing;
use iroha_data_model::{
    IntoKeyValue as _,
    account::{Account, AccountController},
    asset::AssetId,
    isi::{
        InstructionBox, Transfer, Unregister, account_recovery::ReplaceAccountController,
        kaigi::RecordKaigiUsage,
    },
    kaigi::{KaigiRelayHealthStatus, KaigiRelayHop, NewKaigi},
    prelude::Registrable as _,
};

const MINUTE_MS: u64 = 60_000;

fn media_key(call: &KaigiId, seed: u8) -> SetKaigiMediaKeyV1 {
    SetKaigiMediaKeyV1::install(call.clone(), key(seed).public_key())
}

#[test]
fn a_call_opens_fills_and_closes() {
    let mut room = Room::new(2);
    let (host, call) = (room.host.clone(), room.call.clone());
    let (ann, ben) = (room.members[0].clone(), room.members[1].clone());
    room.create(|call| call.title = Some("Daily".into()));
    let opened = room.header();
    assert_eq!(opened.status, KaigiStatus::Active);
    assert_eq!((opened.epoch, opened.live_seats()), (0, 0));

    room.admit(&ann);
    room.admit(&ben);
    let full = room.header();
    assert_eq!(
        (full.epoch, full.live_seats(), full.retained_seats),
        (2, 2, 2)
    );
    assert_eq!(room.roster().len(), 2);

    room.ok(&ann, leave(&call, &ann));
    assert_eq!((room.header().epoch, room.header().live_seats()), (3, 1));
    // A transparent call has nothing to remember about a member who left.
    assert_eq!(room.seat(&ann), None);
    room.refused(&ann, leave(&call, &ann), "ailed to find");

    room.refused(&ben, end(&call), "only the host may end");
    room.ok(&host, end(&call));
    let closed = room.header();
    assert_eq!(closed.status, KaigiStatus::Ended);
    assert_eq!(closed.ended_at_ms, Some(room.now_ms));
    assert_eq!((closed.live_seats(), closed.retained_seats), (0, 1));
    room.refused(&host, end(&call), "already ended");
    room.refused(&host, join(&call, &ann), "not active");
    let world = room.state.world.view();
    assert!(world.kaigi_roster_pages().is_empty());
    assert!(world.kaigi_account_dependencies().is_empty());
}

#[test]
fn an_invitation_admits_once() {
    let mut room = Room::new(2);
    let (host, call) = (room.host.clone(), room.call.clone());
    let (ann, ben) = (room.members[0].clone(), room.members[1].clone());
    room.create(|_| {});
    room.refused(&ann, join(&call, &ann), "fresh host invitation");
    room.refused(&ben, join(&call, &ann), "only the host may invite");
    room.refused(&host, join(&call, &host), "already part of the call");

    room.ok(&host, join(&call, &ann));
    // Inviting twice is one invitation.
    room.ok(&host, join(&call, &ann));
    assert_eq!(room.header().retained_seats, 1);
    room.ok(&ann, join(&call, &ann));
    room.refused(&ann, join(&call, &ann), "already joined");
    room.refused(&host, join(&call, &ann), "already joined");
    room.ok(&ann, leave(&call, &ann));
    room.refused(&ann, join(&call, &ann), "fresh host invitation");

    // The host can take an unused invitation back.
    room.ok(&host, join(&call, &ben));
    room.ok(&host, leave(&call, &ben));
    room.refused(&ben, join(&call, &ben), "fresh host invitation");
    assert_eq!(room.header().retained_seats, 0);
    room.refused(&host, leave(&call, &ben), "ailed to find");
}

#[test]
fn removal_from_a_public_room_bans_until_the_host_lifts_it() {
    let mut room = Room::new(2);
    let (host, call) = (room.host.clone(), room.call.clone());
    let ann = room.members[0].clone();
    room.create(|call| call.room_policy = KaigiRoomPolicy::Public);
    room.ok(&ann, join(&call, &ann));
    room.refused(
        &host,
        join(&call, &room.members[1].clone()),
        "needs only participant",
    );
    // Leaving on one's own is no ban.
    room.ok(&ann, leave(&call, &ann));
    room.ok(&ann, join(&call, &ann));

    room.ok(&host, leave(&call, &ann));
    assert_eq!(
        room.seat(&ann).map(|seat| seat.admission),
        Some(KaigiAdmissionV1::Banned)
    );
    room.refused(&ann, join(&call, &ann), "host revoked admission");
    room.ok(&host, join(&call, &ann));
    assert_eq!(room.seat(&ann), None);
    room.ok(&ann, join(&call, &ann));
}

#[test]
fn a_ban_reaches_a_member_who_left_first() {
    let mut room = Room::new(3);
    let (host, call) = (room.host.clone(), room.call.clone());
    let (ann, ben) = (room.members[0].clone(), room.members[1].clone());
    room.create(|call| call.room_policy = KaigiRoomPolicy::Public);
    // The member sees the host's instruction coming and leaves before it.
    room.ok(&ann, join(&call, &ann));
    room.ok(&ann, leave(&call, &ann));
    let epoch = room.header().epoch;
    room.ok(&host, leave(&call, &ann));
    room.refused(&ann, join(&call, &ann), "host revoked admission");
    // The host can also keep out an account that was never here. Nobody was in the call, so the
    // members keep their media keys.
    room.ok(&host, leave(&call, &ben));
    room.ok(&host, leave(&call, &ben));
    assert_eq!(
        (room.header().retained_seats, room.header().epoch),
        (2, epoch)
    );
    room.check_restart().unwrap();
    // The ban follows the member to a new account ID.
    let ben_now = account(60);
    room.rekey("ben", &ben, &ben_now);
    room.refused(&ben_now, join(&call, &ben_now), "host revoked admission");

    // Only the host bans, and only accounts that exist.
    let cat = room.members[2].clone();
    room.refused(&cat, leave(&call, &ann), "only the host or participant");
    room.refused(&host, leave(&call, &account(61)), "ailed to find");
    room.ok(&host, join(&call, &ben_now));
    room.ok(&ben_now, join(&call, &ben_now));
}

#[test]
fn a_new_account_id_keeps_the_seat_and_the_ban() {
    let mut room = Room::new(2);
    let (host, call) = (room.host.clone(), room.call.clone());
    let (ann, ben) = (room.members[0].clone(), room.members[1].clone());
    let (ann_now, ben_now) = (account(60), account(61));
    room.create(|call| call.room_policy = KaigiRoomPolicy::Public);
    room.ok(&ann, join(&call, &ann));
    room.ok(&ben, join(&call, &ben));
    room.ok(&host, leave(&call, &ben));

    room.rekey("ann", &ann, &ann_now);
    room.rekey("ben", &ben, &ben_now);
    // The new ID is the same participant: it holds the seat, and the ban.
    room.refused(&ann_now, join(&call, &ann_now), "already joined");
    room.refused(&ben_now, join(&call, &ben_now), "host revoked admission");
    room.ok(&ann_now, media_key(&call, 70));
    let live = room.roster();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].owner, ann, "the first account ID owns the seat");
    assert_eq!(
        live[0].media_key,
        Some(iroha_data_model::kaigi::session::KaigiMediaKeyIdV1::new(
            key(70).public_key()
        ))
    );
    // The host can name either ID.
    room.ok(&host, leave(&call, &ann_now));
    assert!(room.roster().is_empty());
}

#[test]
fn an_endless_account_history_stops_its_owner_and_nobody_else() {
    let mut room = Room::new(2);
    let (host, call) = (room.host.clone(), room.call.clone());
    let (ann, ben) = (room.members[0].clone(), room.members[1].clone());
    room.create(|call| call.room_policy = KaigiRoomPolicy::Public);
    room.ok(&ann, join(&call, &ann));
    // Every step of this test ends with the checks of a restarted node.
    room.bury(&ann);
    room.refused(&ann, leave(&call, &ann), "work limit");
    room.ok(&ben, join(&call, &ben));
    room.ok(&host, leave(&call, &ann));
    assert_eq!(room.roster().len(), 1);
    room.refused(&ann, join(&call, &ann), "work limit");
    room.ok(&host, end(&call));
}

#[test]
fn a_transfer_cannot_bring_a_given_up_id_back() {
    let give = |room: &Room, to: &AccountId| {
        let source = AssetId::new(room.asset.clone(), room.members[1].clone());
        Transfer::asset_quantity(source, quantity("1"), to.clone())
    };
    let mut room = Room::new(2);
    let (ann, ben, ann_now) = (
        room.members[0].clone(),
        room.members[1].clone(),
        account(60),
    );
    room.rekey("ann", &ann, &ann_now);
    let gift = give(&room, &ann);
    room.refused(&ben, gift, "retired canonical account-id rekey predecessor");
    // Anybody else can still be sent something first.
    let gift = give(&room, &account(61));
    room.ok(&ben, gift);

    // The frozen baseline has no such rule.
    let mut room = Room::before_selection(2);
    room.rekey("ann", &ann, &ann_now);
    let gift = give(&room, &ann);
    room.ok(&ben, gift);
}

fn replace(account: &AccountId, seed: u8) -> ReplaceAccountController {
    ReplaceAccountController {
        account: account.clone(),
        new_controller: AccountController::single(key(seed).public_key().clone()),
    }
}

#[test]
fn a_member_with_an_alias_changes_its_key_and_keeps_its_seat() {
    let mut room = Room::new(2);
    let (host, call) = (room.host.clone(), room.call.clone());
    let (ann, ben) = (room.members[0].clone(), room.members[1].clone());
    let (host_now, ann_now) = (account(60), account(61));
    room.create(|_| {});
    room.admit(&ann);
    let seat = room.roster()[0].clone();
    // The call finds a new ID through the alias. Without one the seat would belong to nobody.
    for (account, seed) in [(&host, 60), (&ann, 61)] {
        let lost = "without durable account-alias continuity";
        room.refused(account, replace(account, seed), lost);
    }
    // An account that no call counts on needs none.
    room.ok(&ben, replace(&ben, 62));
    room.name("host", &host);
    room.name("ann", &ann);
    room.ok(&host, replace(&host, 60));
    room.ok(&ann, replace(&ann, 61));

    assert_eq!(room.roster(), [seat]);
    room.ok(&ann_now, media_key(&call, 70));
    room.ok(&ann_now, leave(&call, &ann_now));
    assert!(room.roster().is_empty());
    room.ok(&host_now, end(&call));
}

#[test]
fn a_given_up_id_that_came_back_is_nobody_in_the_call() {
    let mut room = Room::new(2);
    let (host, call) = (room.host.clone(), room.call.clone());
    let (ann, ben) = (room.members[0].clone(), room.members[1].clone());
    let (host_now, ann_now) = (account(60), account(61));
    room.create(|_| {});
    room.admit(&ann);
    room.rekey("host", &host, &host_now);
    room.rekey("ann", &ann, &ann_now);
    // As a transfer could do before the root selected typed calls. Every step of this test ends
    // with the checks of a restarted node.
    room.register(&host);
    room.register(&ann);

    // The former keys open nothing.
    for (former, act) in [
        (&ann, InstructionBox::from(leave(&call, &ann))),
        (&host, leave(&call, &ann).into()),
        (&host, end(&call).into()),
    ] {
        room.refused(former, act, "current ID");
    }
    {
        let world = room.state.world.view();
        for (account, reads) in [
            (&ann, false),
            (&host, false),
            (&ann_now, true),
            (&host_now, true),
        ] {
            let reader = super::readers::KaigiReader::new(&world, account);
            let row = super::readers::KaigiRow::Call(call.clone());
            assert_eq!(
                reader.is_some_and(|reader| reader.may_read(&world, &row)),
                reads
            );
        }
    }
    // Both members go on under their present IDs.
    room.ok(&ann_now, media_key(&call, 70));
    room.ok(&host_now, join(&call, &ben));
    room.ok(&ben, join(&call, &ben));
    room.ok(&ann_now, leave(&call, &ann_now));

    // Rekeyed once more, the former ID would have two successors, and nobody could tell which one
    // is right. Its holder cannot do that to the present account.
    room.refused(&ann, replace(&ann, 62), "an earlier rekey gave up this ID");
    // It may have happened before the root selected typed calls. That stops this lineage, and
    // neither the host nor a node.
    room.ok(&host_now, join(&call, &ann_now));
    room.ok(&ann_now, join(&call, &ann_now));
    room.rekey("again", &ann, &account(63));
    room.refused(&ann_now, leave(&call, &ann_now), "ambiguous");
    room.ok(&host_now, leave(&call, &ann_now));
    assert_eq!(room.roster().len(), 1);
    room.ok(&host_now, end(&call));
}

#[test]
fn one_admission_uses_up_every_invitation_of_a_participant() {
    let mut room = Room::new(2);
    let (host, call) = (room.host.clone(), room.call.clone());
    let (ann, ben) = (room.members[0].clone(), room.members[1].clone());
    room.create(|_| {});
    room.ok(&host, join(&call, &ann));
    room.ok(&host, join(&call, &ben));
    // Both invited accounts turn out to be one participant.
    room.rekey("one", &ann, &ben);
    assert_eq!(room.header().retained_seats, 2);
    room.ok(&ben, join(&call, &ben));
    assert_eq!(
        (room.header().live_seats(), room.header().retained_seats),
        (1, 1)
    );
    room.ok(&host, leave(&call, &ben));
    room.refused(&ben, join(&call, &ben), "fresh host invitation");
}

#[test]
fn media_keys_belong_to_seats_and_start_a_new_epoch() {
    let mut room = Room::new(2);
    let (host, call) = (room.host.clone(), room.call.clone());
    let (ann, ben) = (room.members[0].clone(), room.members[1].clone());
    room.create(|_| {});
    room.admit(&ann);
    let before = room.header().epoch;
    room.refused(&ben, media_key(&call, 70), "only the host and members");
    room.ok(&host, media_key(&call, 71));
    assert_eq!(room.header().epoch, before + 1);
    room.ok(&ann, media_key(&call, 72));
    assert_eq!(room.header().epoch, before + 2);
    assert_eq!(room.roster()[0].epoch, before + 2);
    // Naming the same key again changes nothing.
    room.ok(&ann, media_key(&call, 72));
    room.ok(&host, media_key(&call, 71));
    assert_eq!(room.header().epoch, before + 2);
    room.ok(&ann, SetKaigiMediaKeyV1::withdraw(call.clone()));
    assert_eq!(room.roster()[0].media_key, None);
    // A key does not outlive the presence it was named for.
    room.ok(&ann, media_key(&call, 72));
    room.ok(&ann, leave(&call, &ann));
    room.admit(&ann);
    assert_eq!(room.roster()[0].media_key, None);
}

#[test]
fn a_departure_frees_its_place_on_the_first_page() {
    let mut room = Room::new(200);
    let call = room.call.clone();
    let more: Vec<_> = (0..100_u16)
        .map(|index| {
            let mut seed = [0x5A; 32];
            seed[..2].copy_from_slice(&index.to_le_bytes());
            let key = iroha_crypto::KeyPair::try_from_seed(
                seed.to_vec(),
                iroha_crypto::Algorithm::Ed25519,
            )
            .unwrap();
            AccountId::new(key.public_key().clone())
        })
        .collect();
    room.create(|call| call.room_policy = KaigiRoomPolicy::Public);
    let everyone: Vec<_> = room.members.iter().chain(&more).cloned().collect();
    room.block(|stx| {
        for id in &more {
            let (id, value) = Account::new(id.clone()).build(id).into_key_value();
            stx.world.accounts.insert(id, value);
        }
        for member in &everyone {
            InstructionBox::from(join(&call, member)).execute(member, stx)?;
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(room.header().pages, [256, 44]);
    let first = everyone[3].clone();
    room.ok(&first, leave(&call, &first));
    assert_eq!(room.header().pages, [255, 44]);
    room.ok(&first, join(&call, &first));
    assert_eq!(room.header().pages, [256, 44]);
    assert_eq!(room.roster().len(), 300);

    // Emptying the last page removes it.
    room.block(|stx| {
        for member in &everyone[256..] {
            InstructionBox::from(leave(&call, member)).execute(member, stx)?;
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(room.header().pages, [256]);
    let host = room.host.clone();
    room.ok(&host, end(&call));
    assert!(room.state.world.view().kaigi_roster_pages().is_empty());
}

#[test]
fn the_member_limit_holds() {
    let mut room = Room::new(3);
    let call = room.call.clone();
    let members = room.members.clone();
    room.create(|call| {
        call.room_policy = KaigiRoomPolicy::Public;
        call.max_participants = Some(2);
    });
    room.ok(&members[0], join(&call, &members[0]));
    room.ok(&members[1], join(&call, &members[1]));
    room.refused(&members[2], join(&call, &members[2]), "limit reached");
    room.ok(&members[0], leave(&call, &members[0]));
    room.ok(&members[2], join(&call, &members[2]));
}

#[test]
fn anyone_can_close_a_call_that_ran_out() {
    let mut room = Room::new(2);
    let (host, call) = (room.host.clone(), room.call.clone());
    let (ann, ben) = (room.members[0].clone(), room.members[1].clone());
    room.create(|_| {});
    room.admit(&ann);
    let expiry = room.header().expires_at_ms();
    room.now_ms = expiry - 1;
    room.refused(&ben, end(&call), "only the host may end");
    room.now_ms = expiry + 5;
    room.refused(&ann, leave(&call, &ann), "expired");
    room.refused(&host, join(&call, &ben), "expired");
    room.refused(&ann, media_key(&call, 70), "expired");
    room.refused(
        &ben,
        EndKaigi {
            ended_at_ms: Some(expiry),
            ..end(&call)
        },
        "takes only the Kaigi call ID",
    );
    room.ok(&ben, end(&call));
    assert_eq!(room.header().ended_at_ms, Some(expiry));
}

#[test]
fn a_closed_call_is_removed_in_bounded_steps_and_its_name_is_free_again() {
    let mut room = Room::new(200);
    let (host, call) = (room.host.clone(), room.call.clone());
    let members = room.members.clone();
    room.create(|_| {});
    let first = room.header().instance;
    let guests: Vec<_> = members
        .iter()
        .cloned()
        .chain((100..=255).map(|seed| {
            let key = iroha_crypto::KeyPair::try_from_seed(
                vec![seed; 33],
                iroha_crypto::Algorithm::Ed25519,
            )
            .unwrap();
            AccountId::new(key.public_key().clone())
        }))
        .collect();
    room.block(|stx| {
        for guest in &guests {
            if stx.world.accounts.get(guest).is_none() {
                let (id, value) = Account::new(guest.clone()).build(guest).into_key_value();
                stx.world.accounts.insert(id, value);
            }
            InstructionBox::from(join(&call, guest)).execute(&host, stx)?;
        }
        Ok(())
    })
    .unwrap();
    assert_eq!(room.header().retained_seats, 356);
    let prune = PruneKaigiV1 {
        call_id: call.clone(),
    };
    room.refused(&members[0], prune.clone(), "only a closed Kaigi");
    room.ok(&host, end(&call));
    room.now_ms += KAIGI_CLOSED_RETENTION_MS_V1 - 1;
    room.refused(&members[0], prune.clone(), "stays readable");
    assert_eq!(room.header().retained_seats, 356);
    room.refused(
        &host,
        create(NewKaigi::with_defaults(call.clone(), host.clone())),
        "already exists",
    );

    room.now_ms += 1;
    room.ok(&members[0], prune.clone());
    assert_eq!(room.header().retained_seats, 100);
    room.ok(&members[0], prune);
    let world = room.state.world.view();
    assert!(world.kaigi_calls().is_empty() && world.kaigi_seats().is_empty());
    drop(world);
    room.create(|_| {});
    assert_ne!(room.header().instance, first, "another run of the name");
}

#[test]
fn calls_keep_the_domain_and_their_members_registered() {
    let mut room = Room::new(2);
    let (host, call) = (room.host.clone(), room.call.clone());
    let (ann, ben) = (room.members[0].clone(), room.members[1].clone());
    room.create(|_| {});
    room.admit(&ann);
    room.refused(&host, Unregister::domain(call.domain_id.clone()), "Kaigi");
    room.refused(&ann, Unregister::account(ann.clone()), "Kaigi");
    room.ok(&ben, Unregister::account(ben.clone()));
    room.ok(&host, end(&call));
    room.ok(&ann, Unregister::account(ann.clone()));
}

#[test]
fn a_call_in_domain_metadata_keeps_its_first_handlers() {
    let mut room = Room::before_selection(2);
    let (host, call) = (room.host.clone(), room.call.clone());
    let ann = room.members[0].clone();
    room.refused(&host, media_key(&call, 70), "not");
    // The first selection stores the call in domain metadata.
    room.ok(
        &host,
        create(NewKaigi::with_defaults(call.clone(), host.clone())),
    );
    assert!(room.state.world.view().kaigi_calls().is_empty());
    activate_additions_for_testing(
        &room.state.world,
        crate::runtime::catalog::additions::KAIGI_SESSIONS.module,
    )
    .unwrap();

    room.refused(
        &host,
        create(NewKaigi::with_defaults(call.clone(), host.clone())),
        "already exists",
    );
    room.ok(&host, join(&call, &ann));
    room.ok(&ann, join(&call, &ann));
    room.ok(&host, end(&call));
    assert!(room.state.world.view().kaigi_calls().is_empty());

    room.call = KaigiId::new(call.domain_id, "weekly".parse().unwrap());
    room.create(|_| {});
    assert_eq!(room.header().status, KaigiStatus::Active);
}

#[test]
fn a_host_cannot_bill_another_account_or_store_a_large_profile() {
    let mut room = Room::new(1);
    let host = room.host.clone();
    let ann = room.members[0].clone();
    let template = NewKaigi::with_defaults(room.call.clone(), host.clone());
    room.refused(&ann, create(template.clone()), "only the host account");
    let mut billed = template.clone();
    billed.billing_account = Some(ann);
    room.refused(&host, create(billed), "members pay by deposit");
    let mut large = template.clone();
    large.description = Some("x".repeat(KAIGI_CALL_PROFILE_MAX_BYTES_V1));
    room.refused(&host, create(large), "must not exceed");
    let mut empty = template;
    empty.max_participants = Some(0);
    room.refused(&host, create(empty), "max_participants");
}

#[test]
fn the_host_reports_usage_within_elapsed_time_and_rate() {
    let mut room = Room::new(1);
    let (host, call) = (room.host.clone(), room.call.clone());
    let ann = room.members[0].clone();
    room.create(|call| call.gas_rate_per_minute = 10);
    let report = |duration_ms, billed_gas| RecordKaigiUsage {
        call_id: call.clone(),
        duration_ms,
        billed_gas,
        usage_commitment: None,
        proof: None,
    };
    room.now_ms = START_MS + 2 * MINUTE_MS;
    room.refused(&ann, report(MINUTE_MS, 10), "only the host may record");
    room.refused(&host, report(3 * MINUTE_MS, 30), "exceeds elapsed");
    room.refused(&host, report(MINUTE_MS, 11), "cumulative rate");
    room.refused(&host, report(0, 0), "must be positive");
    room.ok(&host, report(MINUTE_MS, 10));
    room.ok(&host, report(MINUTE_MS, 10));
    room.refused(&host, report(1, 0), "exceeds elapsed");
    let header = room.header();
    assert_eq!(
        (
            header.total_duration_ms,
            header.total_billed_gas,
            header.segments_recorded
        ),
        (2 * MINUTE_MS, 20, 2)
    );
}

#[test]
fn a_route_holds_its_relays_until_it_expires() {
    let mut room = Room::new(5);
    let (host, call) = (room.host.clone(), room.call.clone());
    let relays = room.members[..4].to_vec();
    let hpke = crate::smartcontracts::isi::kaigi::test_relay_hpke_key(0xAA);
    let registration = |relay: &AccountId| RegisterKaigiRelay {
        relay: KaigiRelayRegistration {
            relay_id: relay.clone(),
            hpke_public_key: hpke.clone(),
            bandwidth_class: 1,
        },
    };
    room.block(|stx| {
        for relay in &relays {
            super::super::tests::add_relay_to_allowlist(stx, &call.domain_id, relay);
        }
        Ok(())
    })
    .unwrap();
    for relay in &relays {
        room.ok(relay, registration(relay));
    }
    let manifest = |hops: &[AccountId], expiry_ms| KaigiRelayManifest {
        hops: hops
            .iter()
            .map(|relay| KaigiRelayHop {
                relay_id: relay.clone(),
                hpke_public_key: hpke.clone(),
                weight: 1,
            })
            .collect(),
        expiry_ms,
    };
    let set = |relay_manifest| SetKaigiRelayManifest {
        call_id: call.clone(),
        relay_manifest,
    };
    let expiry = START_MS + 10 * MINUTE_MS;
    room.create(|_| {});
    room.refused(
        &room.members[4].clone(),
        set(Some(manifest(&relays[..3], expiry))),
        "only the host may update",
    );
    // A route names the key under which its relay is registered.
    let other_key = crate::smartcontracts::isi::kaigi::test_relay_hpke_key(0xAB);
    let mut wrong_key = manifest(&relays[..3], expiry);
    wrong_key.hops[1].hpke_public_key.clone_from(&other_key);
    room.refused(
        &host,
        set(Some(wrong_key)),
        "does not match registered value",
    );
    assert_eq!(room.header().relay_route, None);
    room.ok(&host, set(Some(manifest(&relays[..3], expiry))));
    assert_eq!(room.header().relay_route.unwrap().hops.len(), 3);
    let shown = |room: &Room| {
        let world = room.state.world.view();
        KaigiSessionView::find(&world, &call)
            .unwrap()
            .relay_manifest()
    };
    assert_eq!(shown(&room), Some(manifest(&relays[..3], expiry)));
    let retire = |relay: &AccountId| UnregisterKaigiRelay {
        relay_id: relay.clone(),
    };
    room.refused(&relays[0], retire(&relays[0]), "still references");
    let rotate = |relay: &AccountId| RegisterKaigiRelay {
        relay: KaigiRelayRegistration {
            relay_id: relay.clone(),
            hpke_public_key: other_key.clone(),
            bandwidth_class: 1,
        },
    };
    room.refused(
        &relays[0],
        rotate(&relays[0]),
        "cannot rotate the HPKE key for",
    );
    room.ok(
        &host,
        ReportKaigiRelayHealth {
            call_id: call.clone(),
            relay_id: relays[1].clone(),
            status: KaigiRelayHealthStatus::Degraded,
            reported_at_ms: room.now_ms,
            notes: None,
        },
    );
    // Changing the route lets the replaced relay go.
    room.ok(
        &host,
        set(Some(manifest(
            &[relays[3].clone(), relays[1].clone(), relays[2].clone()],
            expiry,
        ))),
    );
    room.ok(&relays[0], retire(&relays[0]));
    room.refused(&relays[3], retire(&relays[3]), "still references");
    room.now_ms = expiry;
    room.ok(&relays[3], retire(&relays[3]));

    // The relay's last report outlives the call that it was about.
    room.ok(&host, end(&call));
    room.now_ms += KAIGI_CLOSED_RETENTION_MS_V1;
    room.ok(
        &host,
        PruneKaigiV1 {
            call_id: call.clone(),
        },
    );
    assert!(room.state.world.view().kaigi_calls().is_empty());
}

#[test]
fn private_members_prove_every_step_and_churn_cannot_hold_the_call_open() {
    use crate::smartcontracts::isi::kaigi::privacy::proof_fixture_v1::prove_authorization_v1;

    let mut room = Room::new(2);
    let (host, call) = (room.host.clone(), room.call.clone());
    let (ann, ben) = (room.members[0].clone(), room.members[1].clone());
    let prove = |room: &mut Room, subject: &AccountId, sequence, action, secret| {
        let (call, host) = (call.clone(), host.clone());
        room.block(|stx| {
            let context =
                context_from_ledger_v1(*stx.network_id(), &call, &host, subject, sequence, action)?;
            let fixture = prove_authorization_v1(stx, context, secret);
            Ok((
                fixture,
                stx.zk
                    .kaigi_authorization_vk
                    .clone()
                    .expect("configured key"),
            ))
        })
        .unwrap()
    };
    // Each block starts from the node's configuration, so name the governed key again.
    fn execute(
        room: &mut Room,
        signer: &AccountId,
        vk: &iroha_config::parameters::actual::VerifyingKeyRef,
        instruction: impl Into<InstructionBox>,
    ) -> Result<(), Error> {
        let instruction = instruction.into();
        room.block(|stx| {
            stx.zk.kaigi_authorization_vk = Some(vk.clone());
            instruction.execute(signer, stx)
        })
    }
    macro_rules! with_proof {
        ($instruction:expr, $fixture:expr) => {{
            let mut instruction = $instruction;
            instruction.commitment = Some($fixture.commitment.clone());
            instruction.nullifier = Some($fixture.nullifier.clone());
            instruction.roster_root = Some($fixture.root);
            instruction.proof = Some($fixture.proof.clone());
            instruction
        }};
    }

    let mut template = NewKaigi::with_defaults(call.clone(), host.clone());
    template.privacy_mode = KaigiPrivacyMode::ZkRosterV1;
    template.room_policy = KaigiRoomPolicy::Public;
    let (opened, vk) = prove(
        &mut room,
        &host,
        0,
        KaigiAuthorizationStateV1::HostCreate,
        7,
    );
    execute(&mut room, &host, &vk, with_proof!(create(template), opened)).unwrap();
    let end_state = KaigiAuthorizationStateV1::HostEnd(room.header().authorization_root());
    let (closing, _) = prove(&mut room, &host, 0, end_state, 7);

    let (joined, _) = prove(&mut room, &ann, 1, KaigiAuthorizationStateV1::Join, 11);
    // A proof admits only the account it names.
    assert!(execute(&mut room, &ben, &vk, with_proof!(join(&call, &ben), joined)).is_err());
    assert!(execute(&mut room, &ann, &vk, join(&call, &ann)).is_err());
    execute(&mut room, &ann, &vk, with_proof!(join(&call, &ann), joined)).unwrap();
    assert_eq!(
        room.roster()[0].commitment,
        Some(joined.commitment.commitment)
    );

    let (left, _) = prove(
        &mut room,
        &ann,
        1,
        KaigiAuthorizationStateV1::Leave(joined.commitment.commitment),
        11,
    );
    execute(&mut room, &ann, &vk, with_proof!(leave(&call, &ann), left)).unwrap();
    // The row stays, so the proof of the first presence never admits a second one.
    assert_eq!(room.seat(&ann).unwrap().sequence, 2);
    assert!(execute(&mut room, &ann, &vk, with_proof!(join(&call, &ann), joined)).is_err());
    let (again, _) = prove(&mut room, &ann, 2, KaigiAuthorizationStateV1::Join, 13);
    execute(&mut room, &ann, &vk, with_proof!(join(&call, &ann), again)).unwrap();

    // The host proved the end before all of this, and the proof still closes the call.
    execute(&mut room, &host, &vk, with_proof!(end(&call), closing)).unwrap();
    assert_eq!(room.header().status, KaigiStatus::Ended);
}

/// Change the stored tables behind the handlers' back.
fn tamper(room: &Room, change: impl FnOnce(&mut crate::state::WorldBlock<'_>)) {
    let mut block = room.state.world.block();
    change(&mut block);
    block.commit();
}

#[test]
fn a_restart_refuses_tables_that_disagree() {
    type Change = fn(&mut crate::state::WorldBlock<'_>, &KaigiId, &AccountId);
    let cases: [(&str, Change); 9] = [
        ("instance does not match", |world, call, _| {
            world.kaigi_calls.get_mut(call).unwrap().instance = Hash::new(b"other");
        }),
        ("page counts are out of bounds", |world, call, _| {
            world.kaigi_calls.get_mut(call).unwrap().pages = vec![300];
        }),
        ("seat count differs", |world, call, _| {
            let header = world.kaigi_calls.get_mut(call).unwrap();
            header.pages = vec![2];
            header.retained_seats = 2;
        }),
        ("a roster page is missing", |world, call, _| {
            world.kaigi_roster_pages.remove(KaigiRosterPageKeyV1 {
                call: call.clone(),
                page: 0,
            });
        }),
        ("no matching retained row", |world, call, owner| {
            world.kaigi_seats.remove(seat_key(call, owner));
        }),
        ("counts other rows", |world, call, _| {
            world.kaigi_calls.get_mut(call).unwrap().retained_seats = 7;
        }),
        ("a seat row belongs to no call", |world, call, owner| {
            let other = KaigiId::new(call.domain_id.clone(), "other".parse().unwrap());
            world
                .kaigi_seats
                .insert(seat_key(&other, owner), KaigiSeatV1::default());
        }),
        ("pages belong to no call", |world, call, _| {
            let key = KaigiRosterPageKeyV1 {
                call: call.clone(),
                page: 0,
            };
            let page = world.kaigi_roster_pages.get(&key).unwrap().clone();
            world
                .kaigi_roster_pages
                .insert(KaigiRosterPageKeyV1 { page: 5, ..key }, page);
        }),
        ("later than the restored ledger time", |world, call, _| {
            let header = world.kaigi_calls.get_mut(call).unwrap();
            header.created_at_ms += MINUTE_MS;
        }),
    ];
    for (reason, change) in cases {
        let mut room = Room::new(1);
        let ann = room.members[0].clone();
        let call = room.call.clone();
        room.create(|_| {});
        room.admit(&ann);
        tamper(&room, |world| change(world, &call, &ann));
        let error = room.check_restart().expect_err(reason);
        assert!(error.contains(reason), "expected `{reason}`, got `{error}`");
    }
}

#[test]
fn ranges_cover_exactly_one_call_and_one_domain() {
    let mut room = Room::new(2);
    let (host, call) = (room.host.clone(), room.call.clone());
    let members = room.members.clone();
    for name in ["a", "daily", "z"] {
        room.call = KaigiId::new(call.domain_id.clone(), name.parse().unwrap());
        room.create(|_| {});
        for member in &members {
            room.ok(&host, join(&room.call.clone(), member));
        }
    }
    let world = room.state.world.view();
    let owners: Vec<_> = world
        .kaigi_seats()
        .range(KaigiSeatsOfCall::new(&call))
        .map(|(key, _)| (key.call == call, key.owner.clone()))
        .collect();
    assert_eq!(owners.len(), 2);
    assert!(owners.iter().all(|(same, _)| *same));
    assert_eq!(
        rows::first_call_in_domain(&world, &call.domain_id).map(|id| id.call_name.as_ref()),
        Some("a")
    );
    let other = DomainId::try_new("aaa", "universal").unwrap();
    assert_eq!(rows::first_call_in_domain(&world, &other), None);
}

#[test]
fn rows_are_open_only_to_the_people_they_are_about() {
    use norito::codec::Encode as _;

    let mut room = Room::new(4);
    let (host, call) = (room.host.clone(), room.call.clone());
    let [ann, ben, cid, dan] = [0, 1, 2, 3].map(|index| room.members[index].clone());
    room.create(|_| {});
    room.admit(&ann);
    room.ok(&host, join(&call, &ben));
    let page = KaigiRow::Page(KaigiRosterPageKeyV1 {
        call: call.clone(),
        page: 0,
    });
    let rows = |owner: &AccountId| {
        [
            KaigiRow::Call(call.clone()),
            page.clone(),
            KaigiRow::Seat(seat_key(&call, owner)),
            KaigiRow::Deposit(seat_key(&call, owner)),
        ]
    };
    let may = |room: &Room, reader: &AccountId, owner: &AccountId| {
        let world = room.state.world.view();
        KaigiReader::new(&world, reader)
            .map(|reader| rows(owner).map(|row| reader.may_read(&world, &row)))
    };
    // The host reads everything, a member the room, an invited account the call.
    assert_eq!(may(&room, &host, &ann), Some([true; 4]));
    assert_eq!(may(&room, &ann, &ann), Some([true; 4]));
    assert_eq!(may(&room, &ann, &ben), Some([true, true, false, false]));
    assert_eq!(may(&room, &ben, &ann), Some([true, false, false, false]));
    assert_eq!(may(&room, &cid, &ann), Some([false; 4]));

    // Rights follow the participant to a new account ID, and the old ID has none.
    let ann_now = account(60);
    room.rekey("ann", &ann, &ann_now);
    assert_eq!(may(&room, &ann_now, &ann), Some([true; 4]));
    assert_eq!(may(&room, &ann, &ann), None);

    // An eviction closes the room at once.
    room.ok(&host, leave(&call, &ann_now));
    assert_eq!(may(&room, &ann_now, &ann), Some([false, false, true, true]));

    // Anyone who is not banned can look at a public call, but not at its members.
    room.call = KaigiId::new(call.domain_id.clone(), "open".parse().unwrap());
    room.create(|call| call.room_policy = KaigiRoomPolicy::Public);
    let open = room.call.clone();
    let reads = |room: &Room, reader: &AccountId| {
        let world = room.state.world.view();
        let page = KaigiRow::Page(KaigiRosterPageKeyV1 {
            call: open.clone(),
            page: 0,
        });
        let reader = KaigiReader::new(&world, reader).unwrap();
        [KaigiRow::Call(open.clone()), page].map(|row| reader.may_read(&world, &row))
    };
    assert_eq!(reads(&room, &dan), [true, false]);
    room.ok(&dan, join(&open, &dan));
    assert_eq!(reads(&room, &dan), [true, true]);
    room.ok(&host, leave(&open, &dan));
    assert_eq!(reads(&room, &dan), [false, false]);

    // Whoever was in the call when it closed can still learn that it did.
    room.ok(&host, join(&open, &dan));
    room.ok(&dan, join(&open, &dan));
    room.ok(&host, end(&open));
    assert!(reads(&room, &dan)[0]);
    room.call = call.clone();
    room.admit(&cid);
    room.ok(&host, end(&call));
    assert_eq!(may(&room, &cid, &cid).map(|rows| rows[0]), Some(true));
    assert_eq!(may(&room, &dan, &cid), Some([false; 4]));

    // A key is a row only in its exact stored form.
    let bytes = open.encode();
    assert_eq!(
        KaigiRow::parse("world.kaigi_calls", &bytes),
        Some(KaigiRow::Call(open))
    );
    assert_eq!(KaigiRow::parse("world.domains", &bytes), None);
    assert_eq!(KaigiRow::parse("world.kaigi_seats", &bytes), None);
    let longer = [bytes.as_slice(), &[0]].concat();
    assert_eq!(KaigiRow::parse("world.kaigi_calls", &longer), None);
}

#[test]
fn nobody_reads_rows_before_the_addition_is_selected() {
    let room = Room::before_selection(1);
    let world = room.state.world.view();
    assert!(KaigiReader::new(&world, &room.host).is_none());
}

#[test]
fn a_client_learns_its_standing_and_the_members() {
    let mut room = Room::new(3);
    let (host, call) = (room.host.clone(), room.call.clone());
    let [ann, ben, cid] = [0, 1, 2].map(|index| room.members[index].clone());
    room.create(|_| {});
    let ask = |room: &Room, account: &AccountId| {
        let world = room.state.world.view();
        let view = KaigiSessionView::find(&world, &call).unwrap();
        let (standing, admitted) = view.participation(account).unwrap();
        (
            standing.original_account,
            standing.is_host,
            standing.active,
            admitted,
        )
    };
    let owners = |room: &Room| {
        let world = room.state.world.view();
        let view = KaigiSessionView::find(&world, &call).unwrap();
        view.members()
            .unwrap()
            .into_iter()
            .cloned()
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(ask(&room, &host), (host.clone(), true, true, false));
    assert_eq!(ask(&room, &ann), (ann.clone(), false, false, false));
    room.ok(&host, join(&call, &ann));
    assert_eq!(ask(&room, &ann), (ann.clone(), false, false, true));
    room.ok(&ann, join(&call, &ann));
    assert_eq!(ask(&room, &ann), (ann.clone(), false, true, false));
    room.admit(&ben);
    assert_eq!(owners(&room), [ann.clone(), ben.clone()].into());

    // The seat stays with its first owner, and only the present ID can act on it.
    let ann_now = account(60);
    room.rekey("ann", &ann, &ann_now);
    assert_eq!(ask(&room, &ann_now), (ann.clone(), false, true, false));
    room.ok(&ann_now, leave(&call, &ann_now));
    room.ok(&host, join(&call, &ann_now));
    assert!(ask(&room, &ann_now).3);
    assert!(!ask(&room, &ann).3);
    assert!(!ask(&room, &cid).3);
    assert_eq!(owners(&room), [ben.clone()].into());

    room.ok(&host, end(&call));
    assert!(!ask(&room, &ann_now).3);
    assert_eq!(ask(&room, &ben), (ben.clone(), false, false, false));
    assert!(owners(&room).is_empty());
    let world = room.state.world.view();
    let other = KaigiId::new(call.domain_id.clone(), "other".parse().unwrap());
    assert!(KaigiSessionView::find(&world, &other).is_none());
}
