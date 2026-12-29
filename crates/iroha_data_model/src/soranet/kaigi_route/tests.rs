use super::*;
use iroha_crypto::KeyPair;

const NOW: u64 = 1_800_000_000_000;

fn key(seed: u8) -> PrivateKey {
    KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519)
        .expect("route fixture key")
        .private_key()
        .clone()
}

fn public(seed: u8) -> [u8; 32] {
    route_public_key(&key(seed)).expect("Ed25519 fixture")
}

const HUB: u8 = 1;
const ISSUER: u8 = 2;
const RELAY: u8 = 3;
const HOLDER: u8 = 4;
const OTHER: u8 = 9;

fn grant_body() -> KaigiRouteGrantBodyV1 {
    KaigiRouteGrantBodyV1 {
        hub_public_key: public(HUB),
        channel_id: [0x11; 32],
        issuer_public_key: public(ISSUER),
        max_sessions: 8,
        max_session_bytes: 1 << 30,
        valid_after_ms: NOW - 1_000,
        expires_at_ms: NOW + KAIGI_ROUTE_GRANT_MAX_MS_V1 - 1_000,
    }
}

fn grant() -> KaigiRouteGrantV1 {
    KaigiRouteGrantV1::sign(grant_body(), &key(HUB)).expect("grant")
}

fn ticket_body(grant: &KaigiRouteGrantV1) -> KaigiRouteTicketBodyV1 {
    KaigiRouteTicketBodyV1 {
        channel_id: grant.body.channel_id,
        relay_id: public(RELAY),
        route_id: grant.route_id(&public(RELAY)).expect("route"),
        session_id: [0x22; 32],
        renews: None,
        holder_public_key: public(HOLDER),
        generation: 5,
        may_broadcast: true,
        max_bytes: 1 << 20,
        valid_after_ms: NOW,
        open_before_ms: NOW + 60_000,
        expires_at_ms: NOW + KAIGI_ROUTE_SESSION_MAX_MS_V1,
    }
}

fn ticket(grant: &KaigiRouteGrantV1) -> KaigiRouteTicketV1 {
    KaigiRouteTicketV1::sign(ticket_body(grant), grant, &key(ISSUER)).expect("ticket")
}

const CIRCUIT: KaigiCircuitBindingV1 = KaigiCircuitBindingV1 {
    transcript_hash: [0x33; 32],
    path: KaigiRoutePathV1::Stream(4),
};

fn open() -> KaigiRouteOpenV1 {
    let grant = grant();
    let ticket = ticket(&grant);
    KaigiRouteOpenV1::sign(grant, ticket, &CIRCUIT, &key(HOLDER)).expect("open")
}

fn check(open: &KaigiRouteOpenV1, now_ms: u64) -> Result<()> {
    open.verify(&public(HUB), &public(RELAY), &CIRCUIT, None, now_ms)
}

#[test]
fn an_open_verifies_once_decoded_and_only_on_its_own_circuit_stream() {
    let wire = open().encode_wire().expect("encode");
    assert!(wire.len() <= KAIGI_ROUTE_CREDENTIAL_MAX_BYTES_V1);
    let open = KaigiRouteOpenV1::decode_wire(&wire).expect("decode");
    check(&open, NOW).expect("valid open");

    for circuit in [
        KaigiCircuitBindingV1 {
            transcript_hash: [0x34; 32],
            ..CIRCUIT
        },
        KaigiCircuitBindingV1 {
            path: KaigiRoutePathV1::Stream(8),
            ..CIRCUIT
        },
    ] {
        assert_eq!(
            open.verify(&public(HUB), &public(RELAY), &circuit, None, NOW),
            Err(KaigiRouteError::Signature)
        );
    }
    assert_eq!(
        open.verify(&public(HUB), &public(OTHER), &CIRCUIT, None, NOW),
        Err(KaigiRouteError::Binding),
        "another relay cannot redeem the ticket"
    );
    assert_eq!(
        open.verify(&public(OTHER), &public(RELAY), &CIRCUIT, None, NOW),
        Err(KaigiRouteError::Binding),
        "a relay forwards only to its configured hub"
    );
}

#[test]
fn strict_tickets_bind_only_one_exit_lane_and_never_a_quic_stream() {
    use KaigiRoutePathV1::{Stream, StrictExit};
    let path = |path| KaigiCircuitBindingV1 { path, ..CIRCUIT };
    let grant = grant();
    let ticket = ticket(&grant);
    let prove = |p| KaigiRouteOpenV1::sign(grant.clone(), ticket.clone(), &path(p), &key(HOLDER));
    let strict = prove(StrictExit(4)).expect("strict proof");
    let verify = |p| strict.verify(&public(HUB), &public(RELAY), &path(p), None, NOW);
    assert_eq!(verify(StrictExit(4)), Ok(()));
    for other in [StrictExit(5), Stream(4), Stream(8)] {
        assert_eq!(verify(other), Err(KaigiRouteError::Signature));
    }
    for invalid in [
        StrictExit(0),
        Stream(0),
        Stream(1),
        Stream(2),
        Stream(1 << 62),
    ] {
        assert_eq!(prove(invalid), Err(KaigiRouteError::Binding));
    }
    assert_eq!(
        prove(Stream(4)).unwrap().verify(
            &public(HUB),
            &public(RELAY),
            &path(StrictExit(4)),
            None,
            NOW
        ),
        Err(KaigiRouteError::Signature)
    );
}

#[test]
fn every_byte_of_the_wire_message_is_authenticated() {
    let wire = open().encode_wire().expect("encode");
    for index in 0..wire.len() {
        let mut changed = wire.clone();
        changed[index] ^= 1;
        assert!(
            KaigiRouteOpenV1::decode_wire(&changed)
                .and_then(|open| check(&open, NOW))
                .is_err(),
            "changed byte {index} was accepted"
        );
    }
    for malformed in [&wire[..wire.len() - 1], &[], &[0; 5_000][..]] {
        assert_eq!(
            KaigiRouteOpenV1::decode_wire(malformed),
            Err(KaigiRouteError::Encoding)
        );
    }
}

#[test]
fn windows_are_half_open_and_bounded() {
    let open = open();
    assert_eq!(check(&open, NOW - 1), Err(KaigiRouteError::NotYetValid));
    check(&open, NOW + 59_999).expect("last open millisecond");
    assert_eq!(check(&open, NOW + 60_000), Err(KaigiRouteError::Expired));

    let grant = grant();
    let edits: [fn(&mut KaigiRouteTicketBodyV1); 6] = [
        |b| b.open_before_ms = b.valid_after_ms,
        |b| b.open_before_ms = b.valid_after_ms + KAIGI_ROUTE_OPEN_WINDOW_MAX_MS_V1 + 1,
        |b| b.expires_at_ms = b.open_before_ms - 1,
        |b| b.expires_at_ms = b.valid_after_ms + KAIGI_ROUTE_SESSION_MAX_MS_V1 + 1,
        |b| b.valid_after_ms = NOW - 1_001,
        |b| b.valid_after_ms = u64::MAX,
    ];
    for (index, edit) in edits.into_iter().enumerate() {
        let mut body = ticket_body(&grant);
        edit(&mut body);
        assert_eq!(
            KaigiRouteTicketV1::sign(body, &grant, &key(ISSUER)),
            Err(KaigiRouteError::Window),
            "window edit {index}"
        );
    }
    for (valid_after_ms, expires_at_ms) in [
        (NOW, NOW),
        (NOW + 1, NOW),
        (NOW, NOW + KAIGI_ROUTE_GRANT_MAX_MS_V1 + 1),
    ] {
        let body = KaigiRouteGrantBodyV1 {
            valid_after_ms,
            expires_at_ms,
            ..grant_body()
        };
        assert_eq!(
            KaigiRouteGrantV1::sign(body, &key(HUB)),
            Err(KaigiRouteError::Window)
        );
    }
}

#[test]
fn tickets_stay_inside_their_grant() {
    let grant = grant();
    let edits: [(fn(&mut KaigiRouteTicketBodyV1), KaigiRouteError); 7] = [
        (|b| b.channel_id = [0x12; 32], KaigiRouteError::Binding),
        (|b| b.route_id = [0x12; 32], KaigiRouteError::Binding),
        (|b| b.relay_id = public(OTHER), KaigiRouteError::Binding),
        (
            |b| b.max_bytes = (1 << 30) + 1,
            KaigiRouteError::Field("max_bytes"),
        ),
        (|b| b.max_bytes = 0, KaigiRouteError::Field("max_bytes")),
        (
            |b| b.session_id = [0; 32],
            KaigiRouteError::Field("session_id"),
        ),
        (
            |b| b.renews = Some(b.session_id),
            KaigiRouteError::Field("renews"),
        ),
    ];
    for (edit, expected) in edits {
        let mut body = ticket_body(&grant);
        edit(&mut body);
        assert_eq!(
            KaigiRouteTicketV1::sign(body, &grant, &key(ISSUER)),
            Err(expected)
        );
    }
    assert_eq!(
        KaigiRouteTicketV1::sign(ticket_body(&grant), &grant, &key(OTHER)),
        Err(KaigiRouteError::Key)
    );

    // A second grant of the same channel to the same issuer is another route.
    let mut body = grant_body();
    body.max_sessions += 1;
    let widened = KaigiRouteGrantV1::sign(body, &key(HUB)).expect("second grant");
    assert_eq!(
        ticket(&grant).verify(&widened, &public(RELAY), NOW),
        Err(KaigiRouteError::Binding)
    );
}

#[test]
fn a_renewal_continues_exactly_the_live_session() {
    let grant = grant();
    let renewal = KaigiRouteTicketV1::sign(
        KaigiRouteTicketBodyV1 {
            session_id: [0x23; 32],
            renews: Some([0x22; 32]),
            ..ticket_body(&grant)
        },
        &grant,
        &key(ISSUER),
    )
    .expect("renewal ticket");
    let renewal = KaigiRouteOpenV1::sign(grant, renewal, &CIRCUIT, &key(HOLDER)).expect("renewal");
    let verify = |renews: Option<&Digest32>| {
        renewal.verify(&public(HUB), &public(RELAY), &CIRCUIT, renews, NOW)
    };
    verify(Some(&[0x22; 32])).expect("continues the live session");
    assert_eq!(verify(None), Err(KaigiRouteError::Binding));
    assert_eq!(verify(Some(&[0x24; 32])), Err(KaigiRouteError::Binding));
}

#[test]
fn a_revocation_ends_named_sessions_their_renewals_and_old_generations() {
    let grant = grant();
    let body = KaigiRouteRevocationBodyV1 {
        channel_id: grant.body.channel_id,
        sequence: 1,
        min_generation: 5,
        revoked_sessions: vec![[0x22; 32], [0x40; 32]],
        issued_at_ms: NOW,
    };
    let revocation = KaigiRouteRevocationV1::sign(body.clone(), &key(ISSUER)).expect("revocation");
    let wire = revocation.encode_wire().expect("encode");
    let revocation = KaigiRouteRevocationV1::decode_wire(&wire).expect("decode");
    revocation.verify(&grant.body).expect("issuer signature");

    let live = KaigiRouteTicketBodyV1 {
        session_id: [0x30; 32],
        ..ticket_body(&grant)
    };
    revocation.admit(&live).expect("unnamed current session");
    for ended in [
        ticket_body(&grant),
        KaigiRouteTicketBodyV1 {
            renews: Some([0x22; 32]),
            ..live.clone()
        },
        KaigiRouteTicketBodyV1 {
            generation: 4,
            ..live
        },
    ] {
        assert_eq!(revocation.admit(&ended), Err(KaigiRouteError::Revoked));
    }

    let forged = KaigiRouteRevocationV1::sign(body.clone(), &key(OTHER)).expect("other signer");
    assert_eq!(forged.verify(&grant.body), Err(KaigiRouteError::Signature));
    for revoked_sessions in [
        vec![[0x40; 32], [0x22; 32]],
        vec![[0x22; 32], [0x22; 32]],
        (0..=KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1 as u64)
            .map(|index| {
                let mut id = [0; 32];
                id[..8].copy_from_slice(&(index + 1).to_be_bytes());
                id
            })
            .collect(),
    ] {
        assert_eq!(
            KaigiRouteRevocationV1::sign(
                KaigiRouteRevocationBodyV1 {
                    revoked_sessions,
                    ..body.clone()
                },
                &key(ISSUER)
            ),
            Err(KaigiRouteError::Field("revoked_sessions"))
        );
    }
}

#[test]
fn the_largest_revocation_fits_its_wire_bound() {
    let revoked_sessions = (1..=KAIGI_ROUTE_REVOKED_SESSIONS_MAX_V1 as u64)
        .map(|index| {
            let mut id = [0xFF; 32];
            id[..8].copy_from_slice(&index.to_be_bytes());
            id
        })
        .collect();
    let revocation = KaigiRouteRevocationV1::sign(
        KaigiRouteRevocationBodyV1 {
            channel_id: [0x11; 32],
            sequence: u64::MAX,
            min_generation: u64::MAX,
            revoked_sessions,
            issued_at_ms: u64::MAX,
        },
        &key(ISSUER),
    )
    .expect("largest revocation");
    let wire = revocation.encode_wire().expect("encode");
    assert_eq!(KaigiRouteRevocationV1::decode_wire(&wire), Ok(revocation));
}

#[test]
fn the_hub_authenticates_the_relay_and_the_holder_separately() {
    let grant = grant();
    let ticket = ticket(&grant);
    let nonce = [0x55; 32];
    assert_eq!(
        KaigiHubOpenV1::sign(grant.clone(), ticket.clone(), &nonce, &key(OTHER)),
        Err(KaigiRouteError::Key)
    );
    let open = KaigiHubOpenV1::sign(grant, ticket.clone(), &nonce, &key(RELAY)).expect("relay");
    let open = KaigiHubOpenV1::decode_wire(&open.encode_wire().expect("encode")).expect("decode");
    open.verify(&public(HUB), &nonce, NOW).expect("fresh relay");
    assert_eq!(
        open.verify(&public(HUB), &[0x56; 32], NOW),
        Err(KaigiRouteError::Signature),
        "a recorded relay message fails against a new nonce"
    );

    let hello = KaigiHubFrameV1::hello(&ticket, nonce, &key(HUB)).expect("hello");
    let answer = hello
        .answer(&ticket, &public(HUB), &key(HOLDER))
        .expect("answer");
    answer
        .verify_answer(&ticket, &public(HUB), &nonce)
        .expect("holder");
    assert_eq!(
        answer.verify_answer(&ticket, &public(HUB), &[0x56; 32]),
        Err(KaigiRouteError::Signature)
    );
    assert_eq!(
        hello.answer(&ticket, &public(HUB), &key(RELAY)),
        Err(KaigiRouteError::Key),
        "the relay cannot answer for the member"
    );
    let impostor = KaigiHubFrameV1::hello(&ticket, nonce, &key(RELAY)).expect("impostor");
    assert_eq!(
        impostor.answer(&ticket, &public(HUB), &key(HOLDER)),
        Err(KaigiRouteError::Signature),
        "the member detects a relay posing as the hub"
    );
}

#[test]
fn hub_frame_padding_has_one_length_and_only_zero_fill() {
    let frame = KaigiHubFrameV1::Send {
        class: KaigiRouteClassV1::Media,
        to: Some(4),
        payload: vec![0xab; 120],
    };
    let bytes = frame.encode_wire().expect("small frame");
    assert_eq!(bytes.len(), KAIGI_ROUTE_FRAME_BLOCK_BYTES_V1);
    assert_eq!(KaigiHubFrameV1::decode_wire(&bytes), Ok(frame.clone()));
    let mut changed = bytes.clone();
    *changed.last_mut().expect("padding") = 1;
    let mut overlong = bytes.clone();
    overlong.resize(bytes.len() * 2, 0);
    let mut overflow = bytes.clone();
    overflow[..4].copy_from_slice(&u32::MAX.to_be_bytes());
    for malformed in [
        &changed[..],
        &overlong,
        &overflow,
        &bytes[..bytes.len() - 1],
        &bytes[..3],
        &canonical(&frame).unwrap(),
    ] {
        assert_eq!(
            KaigiHubFrameV1::decode_wire(malformed),
            Err(KaigiRouteError::Encoding)
        );
    }
}

#[test]
fn hub_frames_are_bounded_and_canonical() {
    let frame = KaigiHubFrameV1::Deliver {
        class: KaigiRouteClassV1::Media,
        from: u32::MAX,
        payload: vec![0xA5; KAIGI_ROUTE_PAYLOAD_MAX_BYTES_V1],
    };
    let wire = frame.encode_wire().expect("largest payload");
    assert!(wire.len() <= KAIGI_ROUTE_FRAME_MAX_BYTES_V1);
    assert_eq!(KaigiHubFrameV1::decode_wire(&wire), Ok(frame));
    for payload in [vec![], vec![0; KAIGI_ROUTE_PAYLOAD_MAX_BYTES_V1 + 1]] {
        assert_eq!(
            KaigiHubFrameV1::Send {
                class: KaigiRouteClassV1::Control,
                to: None,
                payload,
            }
            .encode_wire(),
            Err(KaigiRouteError::Field("payload"))
        );
    }
    let full = KaigiHubFrameV1::Joined {
        label: KAIGI_ROUTE_MAX_SESSIONS_V1,
        peers: (0..KAIGI_ROUTE_MAX_SESSIONS_V1 - 1).collect(),
    };
    let wire = full.encode_wire().expect("full room");
    assert_eq!(KaigiHubFrameV1::decode_wire(&wire), Ok(full));
    for peers in [vec![2, 1], vec![1, 1], vec![7]] {
        assert_eq!(
            KaigiHubFrameV1::Joined { label: 7, peers }.encode_wire(),
            Err(KaigiRouteError::Field("peers"))
        );
    }
}

#[test]
fn record_headers_bound_the_body_before_allocation() {
    for value in 0..=u8::MAX {
        let Some(kind) = KaigiRouteRecordKindV1::from_u8(value) else {
            assert!(value > 7);
            continue;
        };
        assert_eq!(kind as u8, value);
        let limit = kind.max_body_bytes();
        assert!(limit < KAIGI_ROUTE_HUB_MESSAGE_MAX_BYTES_V1);
        let header = kind.header(limit).expect("largest body");
        assert_eq!(
            KaigiRouteRecordKindV1::parse_header(header),
            Ok((kind, limit))
        );
        for length in [0, limit + 1] {
            assert_eq!(kind.header(length), Err(KaigiRouteError::Encoding));
            let mut header = [value; KAIGI_ROUTE_RECORD_HEADER_BYTES_V1];
            header[1..].copy_from_slice(&u32::try_from(length).unwrap().to_be_bytes());
            assert_eq!(
                KaigiRouteRecordKindV1::parse_header(header),
                Err(KaigiRouteError::Encoding)
            );
        }
    }
    assert!(KaigiRouteRecordKindV1::parse_header([8, 0, 0, 0, 1]).is_err());
}

#[test]
fn hub_closes_bind_the_code_ticket_challenge_and_signer() {
    let opening = ticket(&grant()).digest().expect("ticket");
    let challenge = [0x9a; 32];
    for code in (0..=7).map(|value| KaigiRouteCloseV1::from_u8(value).expect("known code")) {
        let proof = KaigiHubCloseV1::sign(&opening, challenge, code, &key(HUB)).expect("signed");
        let mut bytes = proof.encode_wire().expect("canonical");
        assert_eq!(KaigiHubCloseV1::decode_wire(&bytes), Ok(proof));
        assert_eq!(proof.verify(&public(HUB), &opening, &challenge), Ok(code));
        assert!(proof.verify(&public(OTHER), &opening, &challenge).is_err());
        assert!(proof.verify(&public(HUB), &[0; 32], &challenge).is_err());
        assert!(proof.verify(&public(HUB), &opening, &[0; 32]).is_err());
        bytes.push(0);
        assert!(KaigiHubCloseV1::decode_wire(&bytes).is_err());
        let mut forged = proof;
        forged.code ^= 1;
        assert!(forged.verify(&public(HUB), &opening, &challenge).is_err());
        forged.code = 8;
        assert!(forged.encode_wire().is_err());
        assert!(KaigiHubCloseV1::decode_wire(&canonical(&forged).unwrap()).is_err());
    }
}

#[test]
fn close_codes_round_trip_and_unknown_ones_are_refused() {
    for value in 0..=u8::MAX {
        match KaigiRouteCloseV1::from_u8(value) {
            Some(code) => assert_eq!(code as u8, value),
            None => assert!(value > 7),
        }
    }
}

#[test]
fn replay_ids_separate_issuers_and_sessions() {
    let grant = grant();
    let ticket = ticket(&grant);
    let id = ticket.replay_id(&public(ISSUER));
    assert_ne!(id, ticket.replay_id(&public(OTHER)));
    assert_ne!(id, ticket.body.session_id);
    let mut other = ticket;
    other.body.session_id = [0x24; 32];
    assert_ne!(id, other.replay_id(&public(ISSUER)));
}
