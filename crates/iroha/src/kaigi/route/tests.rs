//! Tickets follow seats, and revocations follow departures.

use iroha_data_model::soranet::kaigi_route::KaigiRouteGrantBodyV1;

use super::*;
use crate::kaigi::tests::{Room, account, identity, key, room};

const NOW: u64 = 5_000_000;

fn raw(key: &KeyPair) -> [u8; 32] {
    route_public_key(key.private_key()).unwrap()
}

fn grant() -> KaigiRouteGrantV1 {
    KaigiRouteGrantV1::sign(
        KaigiRouteGrantBodyV1 {
            hub_public_key: raw(&key(40)),
            channel_id: [4; 32],
            issuer_public_key: raw(&key(41)),
            max_sessions: 8,
            max_session_bytes: 1 << 30,
            valid_after_ms: NOW - 1_000,
            expires_at_ms: NOW + 3_600_000,
        },
        key(40).private_key(),
    )
    .unwrap()
}

fn issuer() -> KaigiRouteIssuer {
    KaigiRouteIssuer::new(grant(), key(41), KaigiRouteLimits::default(), NOW).unwrap()
}

fn ask(
    view: KaigiMediaView<'_>,
    member: &KeyPair,
    holder: u8,
    renews: Option<Digest32>,
) -> KaigiTicketRequest {
    KaigiTicketRequest::new(
        view,
        &identity(member),
        raw(&key(50)),
        raw(&key(holder)),
        renews,
        NOW,
    )
    .unwrap()
}

fn setup() -> (Room, KaigiMediaRoster, KaigiRouteIssuer) {
    let room = room(&key(1), &[&key(2), &key(3)]);
    let state = room.roster();
    (room, state, issuer())
}

#[test]
fn a_member_gets_a_ticket_for_its_own_key_relay_and_session() {
    let (_, state, mut issuer) = setup();
    let view = state.at(20);
    let (host, hub) = (identity(&key(1)), raw(&key(40)));
    for member in [key(1), key(2)] {
        let request = ask(view, &member, 60, None);
        // The account stays between the member and the host's roster.
        let account = account(&member);
        let id = account.id_bytes();
        assert!(
            !request
                .wire()
                .windows(id.as_bytes().len())
                .any(|part| part == id.as_bytes())
        );
        let answer = issuer.answer(view, &host, request.wire(), NOW).unwrap();
        let (grant, ticket) = request.finish(view, &hub, &answer).unwrap();
        grant.verify(&hub, NOW).unwrap();
        ticket.verify(&grant, &raw(&key(50)), NOW).unwrap();
        issuer.revocation().admit(&ticket.body).unwrap();
        assert_eq!(ticket.body.holder_public_key, raw(&key(60)));
        // Asking again, for example after a lost answer, takes no second ticket.
        let again = issuer.answer(view, &host, request.wire(), NOW + 1).unwrap();
        assert_eq!(request.finish(view, &hub, &again).unwrap().1, ticket);

        let renewal = ask(view, &member, 60, Some(ticket.body.session_id));
        let answer = issuer.answer(view, &host, renewal.wire(), NOW + 2).unwrap();
        let (_, renewed) = renewal.finish(view, &hub, &answer).unwrap();
        assert_eq!(renewed.body.renews, Some(ticket.body.session_id));
        // The answer to one request is none to another.
        assert_eq!(
            request.finish(view, &hub, &answer),
            Err(KaigiMediaError::Authentication)
        );
    }
}

#[test]
fn forged_foreign_and_old_requests_get_nothing() {
    let (mut room, state, mut issuer) = setup();
    let view = state.at(20);
    let host = identity(&key(1));
    let request = ask(view, &key(2), 60, None);
    let mut forged: Request = norito::decode_canonical(request.wire()).unwrap();
    forged.body.holder_public_key = raw(&key(61));
    assert_eq!(
        issuer.answer(view, &host, &encode(&forged).unwrap(), NOW),
        Err(KaigiMediaError::Authentication)
    );
    // Another member cannot sign for the seat, not even with a key it did name.
    let mut forged: Request = norito::decode_canonical(request.wire()).unwrap();
    forged.seal = identity(&key(3))
        .seal(&forged.body.digest().unwrap())
        .unwrap();
    assert_eq!(
        issuer.answer(view, &host, &encode(&forged).unwrap(), NOW),
        Err(KaigiMediaError::Membership)
    );
    for wire in [&b"nonsense"[..], &vec![0; MAX_MESSAGE_BYTES + 1]] {
        assert_eq!(
            issuer.answer(view, &host, wire, NOW),
            Err(KaigiMediaError::Frame)
        );
    }
    assert_eq!(
        issuer.answer(view, &host, request.wire(), NOW + CLOCK_TOLERANCE_MS + 1),
        Err(KaigiRouteError::Expired.into())
    );
    // Only the host answers.
    assert_eq!(
        issuer.answer(view, &identity(&key(2)), request.wire(), NOW),
        Err(KaigiMediaError::Membership)
    );
    // Nobody can continue another's session.
    issuer.answer(view, &host, request.wire(), NOW).unwrap();
    let session = *issuer.issued.keys().next().unwrap();
    for (member, holder) in [(key(3), 60), (key(2), 61)] {
        let theft = ask(view, &member, holder, Some(session));
        assert_eq!(
            issuer.answer(view, &host, theft.wire(), NOW),
            Err(KaigiRouteError::Binding.into())
        );
    }
    room.leave(&account(&key(2)));
    let left = room.roster();
    assert_eq!(
        issuer.answer(left.at(21), &host, request.wire(), NOW),
        Err(KaigiMediaError::Membership)
    );
}

#[test]
fn an_answer_that_is_not_the_hosts_opens_nothing() {
    let (_, state, mut issuer) = setup();
    let view = state.at(20);
    let (host, hub) = (identity(&key(1)), raw(&key(40)));
    let request = ask(view, &key(2), 60, None);
    let wire = issuer.answer(view, &host, request.wire(), NOW).unwrap();
    let refused = |answer: &Answer, hub: &[u8; 32]| {
        request
            .finish(view, hub, &encode(answer).unwrap())
            .unwrap_err()
    };
    let read = || -> Answer { norito::decode_canonical(&wire).unwrap() };
    assert_eq!(
        refused(&read(), &raw(&key(42))),
        KaigiRouteError::Binding.into()
    );
    let mut other = read();
    other.ticket.body.max_bytes -= 1;
    assert_eq!(refused(&other, &hub), KaigiMediaError::Authentication);
    // A member that is not the host, with a complete channel of its own on the same hub.
    let mallory = identity(&key(3));
    let sign = |answer: &mut Answer, signer: &KaigiMediaIdentity| {
        answer.seal = signer
            .seal(&Answer::message(&request.digest, &answer.grant, &answer.ticket).unwrap())
            .unwrap();
    };
    let mut other = read();
    sign(&mut other, &mallory);
    assert_eq!(refused(&other, &hub), KaigiMediaError::Authentication);
    // Even the host cannot give out a ticket for another key.
    let foreign = ask(view, &key(3), 61, None);
    issuer.answer(view, &host, foreign.wire(), NOW).unwrap();
    let mut other = read();
    other.ticket = issuer
        .issued
        .values()
        .find(|issued| issued.request == foreign.digest)
        .unwrap()
        .ticket
        .clone();
    sign(&mut other, &host);
    assert_eq!(refused(&other, &hub), KaigiRouteError::Binding.into());
}

#[test]
fn a_departure_ends_every_session_of_the_member_and_no_other() {
    let (mut room, state, mut issuer) = setup();
    let view = state.at(20);
    let host = identity(&key(1));
    assert_eq!(issuer.update(view, NOW).unwrap(), None);
    let first = issuer.revocation().body.sequence;
    let session = |issuer: &mut KaigiRouteIssuer, member: u8, holder, renews| {
        let request = ask(view, &key(member), holder, renews);
        let answer = issuer.answer(view, &host, request.wire(), NOW).unwrap();
        request
            .finish(view, &raw(&key(40)), &answer)
            .unwrap()
            .1
            .body
    };
    let opened = session(&mut issuer, 2, 60, None);
    let renewed = session(&mut issuer, 2, 60, Some(opened.session_id));
    let second = session(&mut issuer, 2, 61, None);
    let stays = session(&mut issuer, 3, 62, None);
    room.leave(&account(&key(2)));
    let left = room.roster();
    let revocation = issuer
        .update(left.at(21), NOW + 1)
        .unwrap()
        .unwrap()
        .clone();
    revocation.verify(&grant().body).unwrap();
    assert!(revocation.body.sequence > first);
    for gone in [&opened, &renewed, &second] {
        assert_eq!(revocation.admit(gone), Err(KaigiRouteError::Revoked));
    }
    revocation.admit(&stays).unwrap();
    assert_eq!(issuer.update(left.at(22), NOW + 2).unwrap(), None);
    // A new media key means that the old one no longer speaks for the member.
    room.set_key(&account(&key(3)), Some(key(9).public_key()));
    let changed = room.roster();
    let next = issuer.update(changed.at(23), NOW + 3).unwrap().unwrap();
    assert_eq!(next.admit(&stays), Err(KaigiRouteError::Revoked));
    assert_eq!(next.admit(&opened), Err(KaigiRouteError::Revoked));
    assert!(next.body.sequence > revocation.body.sequence);
    // Nothing is kept beyond the time a ticket could still be used.
    let end = opened.expires_at_ms + BACKDATE_MS;
    assert_eq!(issuer.update(changed.at(24), end).unwrap(), None);
    assert!(issuer.ended.is_empty() && issuer.issued.is_empty());
}

#[test]
fn a_mass_departure_or_restart_ends_the_whole_generation() {
    let (mut room, state, mut issuer) = setup();
    let view = state.at(20);
    let host = identity(&key(1));
    let request = ask(view, &key(3), 62, None);
    issuer.answer(view, &host, request.wire(), NOW).unwrap();
    let stays = issuer.issued.values().next().unwrap().ticket.body.clone();
    for n in 0..KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1 {
        let mut session = [7; 32];
        session[..8].copy_from_slice(&n.to_le_bytes());
        let owner = account(&key(9));
        issuer.ended.insert(session, (stays.expires_at_ms, owner));
    }
    let gone = ask(view, &key(2), 60, None);
    issuer.answer(view, &host, gone.wire(), NOW).unwrap();
    room.leave(&account(&key(2)));
    let left = room.roster();
    let revocation = issuer
        .update(left.at(21), NOW + 1)
        .unwrap()
        .unwrap()
        .clone();
    assert!(revocation.body.revoked_sessions.is_empty());
    assert_eq!(revocation.admit(&stays), Err(KaigiRouteError::Revoked));
    // The member who is still here gets a ticket of the new generation.
    let request = ask(left.at(21), &key(3), 63, None);
    let answer = issuer
        .answer(left.at(21), &host, request.wire(), NOW + 2)
        .unwrap();
    let (_, ticket) = request
        .finish(left.at(21), &raw(&key(40)), &answer)
        .unwrap();
    issuer.revocation().admit(&ticket.body).unwrap();

    let restarted =
        KaigiRouteIssuer::new(grant(), key(41), KaigiRouteLimits::default(), NOW + 9).unwrap();
    let revocation = restarted.revocation();
    assert!(revocation.body.sequence > issuer.revocation().body.sequence);
    assert_eq!(
        revocation.admit(&ticket.body),
        Err(KaigiRouteError::Revoked)
    );
}

#[test]
fn a_new_media_key_gives_no_new_allowance_of_tickets() {
    let (mut room, state, mut issuer) = setup();
    let host = identity(&key(1));
    for holder in 0..MAX_TICKETS {
        let request = ask(state.at(20), &key(2), 100 + holder as u8, None);
        issuer
            .answer(state.at(20), &host, request.wire(), NOW)
            .unwrap();
    }
    // The change ends all sixteen sessions. They count until their tickets run out.
    room.set_key(&account(&key(2)), Some(key(9).public_key()));
    let changed = room.roster();
    issuer.update(changed.at(21), NOW + 1).unwrap().unwrap();
    assert_eq!(issuer.ended.len(), MAX_TICKETS);
    let member = KaigiMediaIdentity::new(account(&key(2)), key(9));
    let request = KaigiTicketRequest::new(
        changed.at(21),
        &member,
        raw(&key(50)),
        raw(&key(150)),
        None,
        NOW + 1,
    )
    .unwrap();
    assert_eq!(
        issuer.answer(changed.at(21), &host, request.wire(), NOW + 1),
        Err(KaigiMediaError::Budget)
    );
}

#[test]
fn the_host_can_end_every_session_at_once() {
    let (_, state, mut issuer) = setup();
    let view = state.at(20);
    let host = identity(&key(1));
    let request = ask(view, &key(2), 60, None);
    issuer.answer(view, &host, request.wire(), NOW).unwrap();
    let ticket = issuer.issued.values().next().unwrap().ticket.body.clone();
    let first = issuer.revocation().body.sequence;
    let last = issuer.end_all(NOW).unwrap().clone();
    last.verify(&grant().body).unwrap();
    assert!(last.body.sequence > first);
    assert_eq!(last.admit(&ticket), Err(KaigiRouteError::Revoked));
    assert!(issuer.issued.is_empty() && issuer.ended.is_empty());
}

#[test]
fn one_member_cannot_take_all_tickets_and_none_outlives_its_grant() {
    let (_, state, mut issuer) = setup();
    let view = state.at(20);
    let host = identity(&key(1));
    let mut holder = 100;
    let mut request = |member: u8| {
        holder += 1;
        ask(view, &key(member), holder, None)
    };
    for _ in 0..MAX_TICKETS {
        issuer.answer(view, &host, request(2).wire(), NOW).unwrap();
    }
    assert_eq!(
        issuer.answer(view, &host, request(2).wire(), NOW),
        Err(KaigiMediaError::Budget)
    );
    issuer.answer(view, &host, request(3).wire(), NOW).unwrap();
    let limits = KaigiRouteLimits::default();
    let later = NOW + limits.session_ms + BACKDATE_MS;
    issuer
        .answer(view, &host, request(2).wire(), later)
        .unwrap_err();
    issuer.forget_expired(later);
    assert!(issuer.issued.is_empty());

    let end = grant().body.expires_at_ms;
    let last = KaigiTicketRequest::new(
        view,
        &identity(&key(2)),
        raw(&key(50)),
        raw(&key(60)),
        None,
        end - 10,
    )
    .unwrap();
    issuer.answer(view, &host, last.wire(), end - 10).unwrap();
    let ticket = &issuer.issued.values().next().unwrap().ticket;
    assert_eq!(ticket.body.expires_at_ms, end);
    assert_eq!(ticket.body.open_before_ms, end);
    for (key, limits, now) in [
        (key(42), limits, NOW),
        (key(41), limits, end),
        (
            key(41),
            KaigiRouteLimits {
                session_ms: OPEN_MS - 1,
                ..limits
            },
            NOW,
        ),
        (
            key(41),
            KaigiRouteLimits {
                session_ms: KAIGI_ROUTE_SESSION_MAX_MS_V1,
                ..limits
            },
            NOW,
        ),
        (
            key(41),
            KaigiRouteLimits {
                max_bytes: 0,
                ..limits
            },
            NOW,
        ),
        (
            key(41),
            KaigiRouteLimits {
                max_bytes: u64::MAX,
                ..limits
            },
            NOW,
        ),
    ] {
        assert!(KaigiRouteIssuer::new(grant(), key, limits, now).is_err());
    }
}
