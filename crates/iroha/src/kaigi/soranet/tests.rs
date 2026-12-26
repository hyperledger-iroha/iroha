//! Tickets between a member and the host's desk, each with its own certified view.

use iroha_data_model::{
    soranet::kaigi_route::{KaigiRouteGrantBodyV1, KaigiRouteGrantV1, route_public_key},
    sumeragi_finality::test_fixtures::NativeFinalityFixture,
};

use super::*;
use crate::kaigi::{
    certified::{
        CertifiedKaigiMediaRoster,
        tests::{Gateway, client, evidence, private_room_since, schema},
    },
    route::KaigiRouteLimits,
    tests::{account, identity, key},
};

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
            valid_after_ms: now_ms() - 60_000,
            expires_at_ms: now_ms() + 3_600_000,
        },
        key(40).private_key(),
    )
    .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn only_the_members_own_view_denies_a_ticket_for_good() {
    // Tickets end with the call, so the ledger's time must be close to the clock's.
    let began = now_ms();
    let mut chain = Box::new(NativeFinalityFixture::start_at("kaigi-desk", began));
    let schema = schema();
    let mut room = private_room_since(&chain, began);
    let reader = || {
        let gateway = Arc::new(Gateway::default());
        let bound = client(chain.chain_id(), chain.network_id(), gateway.clone());
        (
            CertifiedKaigiMediaRoster::new(&bound, room.call.id.clone()),
            gateway,
        )
    };
    let ((mut host, host_gateway), (mut member, member_gateway)) = (reader(), reader());
    let issuer =
        KaigiRouteIssuer::new(grant(), key(41), KaigiRouteLimits::default(), now_ms()).unwrap();
    let desk = Arc::new(KaigiRouteDesk::new(
        host.membership(),
        identity(&key(1)),
        issuer,
    ));
    let tickets = Tickets {
        membership: member.membership(),
        identity: identity(&key(2)),
        hub_public_key: raw(&key(40)),
        line: Arc::clone(&desk),
    };
    let request = |holder| TicketRequest {
        relay_id: raw(&key(50)),
        holder_public_key: raw(&key(holder)),
        renews: None,
    };
    // Neither side has read anything yet.
    assert_eq!(
        tickets.ticket(request(60)).await,
        Err(TicketError::Unavailable)
    );
    assert!(desk.answer(b"nonsense").is_err());

    let first = evidence(&mut chain, &schema, &room);
    first.deliver(&member_gateway);
    member.refresh(&first.tip, &schema).await.unwrap();
    // The host is behind, which says nothing about the member.
    assert_eq!(
        tickets.ticket(request(60)).await,
        Err(TicketError::Unavailable)
    );
    first.deliver(&host_gateway);
    host.refresh(&first.tip, &schema).await.unwrap();
    let IssuedTicket { grant, ticket } = tickets.ticket(request(60)).await.unwrap();
    grant.verify(&raw(&key(40)), now_ms()).unwrap();
    ticket.verify(&grant, &raw(&key(50)), now_ms()).unwrap();
    let before = desk.revocation();
    before.admit(&ticket.body).unwrap();

    // The host's view shows the departure first: the session ends and no ticket follows.
    room.leave(&account(&key(2)));
    let second = evidence(&mut chain, &schema, &room);
    second.deliver(&host_gateway);
    second.deliver(&host_gateway);
    host.refresh(&second.tip, &schema).await.unwrap();
    let after = desk.revocation();
    assert!(after.body.sequence > before.body.sequence);
    assert!(after.admit(&ticket.body).is_err());
    assert_eq!(desk.revocation(), after);
    assert_eq!(
        tickets.ticket(request(61)).await,
        Err(TicketError::Unavailable)
    );
    // The member's own view settles it.
    second.deliver(&member_gateway);
    second.deliver(&member_gateway);
    member.refresh(&second.tip, &schema).await.unwrap();
    assert_eq!(tickets.ticket(request(61)).await, Err(TicketError::Denied));

    // Once the call is over the host has no view, and can still end what is left.
    drop(host);
    let last = desk.end_sessions().unwrap();
    assert!(last.body.min_generation > after.body.min_generation);
}
