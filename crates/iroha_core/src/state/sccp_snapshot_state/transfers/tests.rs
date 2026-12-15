//! Network-bound message and replay checks across two committed World images.
use super::*;
use crate::smartcontracts::isi::sccp::test_support::{authority, sample_route};
use iroha_data_model::sccp::{
    inbound::{SccpBounceStatusV1, SccpInboundSettledV1, SccpSourceLocatorV1},
    outbound::{SccpStatusHeightV1, SccpVoidKindV1, SccpVoidStatusV1},
    reconciliation::{SccpReconciliationRatioV1, SccpReconciliationStateV1},
};
use iroha_sccp::v1::payload::SccpTransferPayloadV1;

const NET: SccpNetworkV1 = SccpNetworkV1::EthereumMainnet;
const HELD: Outbound = Outbound::Voided(SccpVoidStatusV1 {
    kind: SccpVoidKindV1::Expired,
    proven_at_height: 3,
    refund_pending: Some(Reason::Held),
});
const DONE: Outbound = Outbound::Refunded(SccpStatusHeightV1 { height: 4 });

fn route() -> SccpRouteV1 {
    let mut route = sample_route(NET);
    route.escrow = sccp_xor_route_escrow_account_id_v1(&DEFAULT_TEST_NETWORK_ID, NET).unwrap();
    let rev = route.revisions.get_mut(&1).unwrap();
    rev.activation = Activation::InboundOnly;
    rev.ever_activated = true;
    route
}

fn transfer(bounce: bool, status: Outbound) -> ([u8; 32], SccpOutboundMessageRecordV1) {
    let route = route();
    let sender = if bounce { route.escrow } else { authority(1) };
    let bytes = AccountAddress::from_account_id(&sender)
        .unwrap()
        .canonical_bytes()
        .unwrap();
    let p = SccpTransferPayloadV1::outbound(NET, 0, 1, 1_000, 3, bytes, vec![0x44; 20]).unwrap();
    let id = p.message_id(DEFAULT_TEST_NETWORK_ID.as_bytes()).unwrap();
    (
        id,
        SccpOutboundMessageRecordV1 {
            network: NET,
            revision: 1,
            nonce: 0,
            height: 2,
            commitment_index: 0,
            deadline_ms: 1_000,
            sender,
            amount: 3,
            payload: p.encode().unwrap(),
            leaf: hashes::transfer_leaf(&id, &route.revisions[&1].destination_word),
            status,
        },
    )
}

fn burn(nonce: u64, status: Inbound) -> ([u8; 32], SccpInboundRecordV1) {
    let p = SccpTransferPayloadV1::inbound(NET, nonce, 1, 3, vec![0x44; 20], vec![0xfe]).unwrap();
    (
        p.message_id(DEFAULT_TEST_NETWORK_ID.as_bytes()).unwrap(),
        SccpInboundRecordV1 {
            network: NET,
            revision: 1,
            payload: p.encode().unwrap(),
            source_locator: SccpSourceLocatorV1 {
                source_height: 1,
                block_hash: [1; 32],
                index_in_block: 0,
            },
            proven_at_height: 1,
            fee_due: 0,
            status,
        },
    )
}

fn put_transfer(block: &mut WorldBlock<'_>, bounce: bool, status: Outbound) -> [u8; 32] {
    let (id, row) = transfer(bounce, status);
    let mut r = route();
    r.revisions.get_mut(&1).unwrap().next_outbound_nonce = 1;
    block.sccp_routes.insert(NET, r);
    block
        .sccp_block_leaves
        .insert((2, 0), SccpLeafRefV1::transfer(id));
    block.sccp_outbound_by_nonce.insert((NET, 1, 0), id);
    block.sccp_outbound_messages.insert(id, row);
    id
}

fn check(world: &mut WorldData) -> Result<(), SccpRestoreError> {
    check_burn_changes(&mut world.sccp_inbound_messages)?;
    validate_revision_obligations(&mut world.sccp_routes, &mut world.sccp_pending_counts, None)?;
    validate(world, &DEFAULT_TEST_NETWORK_ID)
}

#[test]
fn both_images_require_a_bijection_with_nonces_and_transfer_leaves() {
    for damage in [
        "none",
        "missing",
        "nonce",
        "surplus",
        "leaf",
        "duplicate",
        "counter",
        "digest",
        "sender",
        "face",
        "escrow",
        "payload",
    ] {
        for undo in [false, true] {
            let mut world = World::default();
            for prior in [true, false] {
                let mut block = world.block();
                let id = put_transfer(&mut block, false, Outbound::Recorded);
                if prior == undo {
                    let (_, mut row) = transfer(false, Outbound::Recorded);
                    let mut r = route();
                    r.revisions.get_mut(&1).unwrap().next_outbound_nonce = 1;
                    match damage {
                        "missing" => {
                            block.sccp_outbound_by_nonce.remove((NET, 1, 0));
                        }
                        "nonce" => {
                            block.sccp_outbound_by_nonce.insert((NET, 1, 0), [8; 32]);
                        }
                        "surplus" => {
                            block.sccp_outbound_by_nonce.insert((NET, 1, 1), id);
                        }
                        "leaf" => {
                            block
                                .sccp_block_leaves
                                .insert((2, 0), SccpLeafRefV1::transfer([8; 32]));
                        }
                        "duplicate" => {
                            block
                                .sccp_block_leaves
                                .insert((2, 1), SccpLeafRefV1::transfer(id));
                        }
                        "counter" => {
                            r.revisions.get_mut(&1).unwrap().next_outbound_nonce = u64::MAX
                        }
                        "digest" => row.leaf[0] ^= 1,
                        "sender" => row.sender = authority(2),
                        "face" => row.amount += 1,
                        "escrow" => r.escrow = authority(3),
                        "payload" => row.payload.push(0),
                        "none" => {}
                        _ => unreachable!(),
                    }
                    block.sccp_routes.insert(NET, r);
                    block.sccp_outbound_messages.insert(id, row);
                }
                block.commit();
            }
            assert_eq!(
                check(&mut world).is_ok(),
                damage == "none",
                "{damage}, undo={undo}"
            );
        }
    }
}

fn price(block: &mut WorldBlock<'_>) {
    block
        .sccp_reconciliations
        .try_insert_admitted(
            (NET, 1),
            SccpReconciliationStateV1 {
                opened_at_ms: 1,
                closes_at_ms: 1 + SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1,
                forged_supply: 0,
                rho: Some(SccpReconciliationRatioV1 {
                    backing: 1,
                    denominator: 3,
                }),
                settled_face: 0,
            },
        )
        .unwrap();
}

#[test]
fn only_open_claims_can_be_voided_and_terminals_cannot_reopen() {
    let Outbound::Voided(proof) = HELD else {
        unreachable!()
    };
    let retry = Outbound::Voided(SccpVoidStatusV1 {
        refund_pending: Some(Reason::CreditRefused),
        ..proof
    });
    let changed = Outbound::Voided(SccpVoidStatusV1 {
        kind: SccpVoidKindV1::Frozen,
        ..proof
    });
    let empty = Outbound::Voided(SccpVoidStatusV1 {
        refund_pending: None,
        ..proof
    });
    let early = Outbound::Stranded(SccpStatusHeightV1 { height: 2 });
    for (prior, now, closed, valid) in [
        (Outbound::Recorded, DONE, false, true),
        (Outbound::Recorded, HELD, false, true),
        (HELD, retry, true, true),
        (HELD, changed, false, false),
        (HELD, early, false, false),
        (HELD, empty, false, false),
        (HELD, Outbound::Recorded, false, false),
        (DONE, HELD, false, false),
        (DONE, DONE, true, true),
        (HELD, DONE, true, true),
        (Outbound::Recorded, HELD, true, false),
        (Outbound::Recorded, DONE, true, false),
    ] {
        let mut world = World::default();
        let mut block = world.block();
        put_transfer(&mut block, false, prior);
        block.commit();
        let mut block = world.block();
        put_transfer(&mut block, false, now);
        if closed {
            price(&mut block);
        }
        block.commit();
        assert_eq!(
            check(&mut world).is_ok(),
            valid,
            "{prior:?} → {now:?}, priced={closed}"
        );
    }
    let mut world = World::default();
    let mut block = world.block();
    let id = put_transfer(&mut block, false, DONE);
    block.commit();
    let mut block = world.block();
    block.sccp_outbound_messages.remove(id);
    block.commit();
    assert!(check(&mut world).is_err());
}

#[test]
fn each_bounce_consumes_one_new_escrow_transfer() {
    for case in [
        "valid",
        "reuse",
        "two burns",
        "orphan",
        "wrong sender",
        "refund",
        "wrong amount",
    ] {
        let mut world = World::default();
        let mut block = world.block();
        if case == "reuse" {
            put_transfer(&mut block, true, Outbound::Recorded);
        }
        block.commit();
        let mut block = world.block();
        let target = put_transfer(
            &mut block,
            case != "wrong sender",
            if case == "refund" {
                DONE
            } else {
                Outbound::Recorded
            },
        );
        if case != "orphan" {
            for n in 1..=if case == "two burns" { 2 } else { 1 } {
                let (id, row) = burn(
                    n,
                    Inbound::Bounced(SccpBounceStatusV1 {
                        bounce_message_id: target,
                        payout: if case == "wrong amount" { 2 } else { 3 },
                    }),
                );
                block.sccp_inbound_messages.insert(id, row);
            }
        }
        block.commit();
        if matches!(case, "valid" | "wrong sender") {
            // A non-escrow transfer contributes no scratch slot. Give both cases
            // one slot so the wrong sender must fail the identity check itself.
            let data: &mut WorldData = &mut world;
            let result = check_burns(
                &DEFAULT_TEST_NETWORK_ID,
                &data.sccp_routes.history(),
                &data.sccp_outbound_messages.history(),
                &data.sccp_inbound_messages.history(),
                |_, _| None,
                1,
                &AllocationBudget::new(32),
            );
            assert_eq!(result.is_ok(), case == "valid", "{case}");
        }
        assert_eq!(check(&mut world).is_ok(), case == "valid", "{case}");
        if case == "valid" {
            world.block().commit();
            check(&mut world).expect("both records predate this block");
        }
    }
}

#[test]
fn grace_is_bounded_on_enrollment_and_a_completed_burn_cannot_return() {
    let min = SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1;
    let max = SCCP_MAX_FORGERY_EVIDENCE_GRACE_MS_V1;
    for (delay, closed, valid) in [
        (min, false, true),
        (max, false, true),
        (min - 1, false, false),
        (max + 1, false, false),
        (min, true, false),
    ] {
        let mut world = World::default();
        let mut block = world.block();
        block.sccp_routes.insert(NET, route());
        *block.sccp_liability_clock.get_mut() = 10;
        let (id, row) = burn(1, Inbound::pending(Reason::Held));
        block.sccp_inbound_messages.insert(id, row.clone());
        block.sccp_release_at.insert(hex::encode(id), 10 + delay);
        if closed {
            price(&mut block);
        }
        block.commit();
        assert_eq!(
            check(&mut world).is_ok(),
            valid,
            "delay={delay}, priced={closed}"
        );
        if !valid {
            continue;
        }
        let mut block = world.block();
        *block.sccp_liability_clock.get_mut() = 10 + delay;
        block.commit();
        check(&mut world).expect("aged unlock");
        let mut block = world.block();
        let mut settled = row.clone();
        settled.status = Inbound::Released(SccpInboundSettledV1 {
            height: 3,
            payout: 3,
        });
        block.sccp_inbound_messages.insert(id, settled);
        block.sccp_release_at.remove(hex::encode(id));
        block.commit();
        check(&mut world).unwrap();
        let mut block = world.block();
        block.sccp_inbound_messages.insert(id, row);
        block.commit();
        assert!(check(&mut world).is_err());
    }
}

#[test]
fn scratch_space_is_charged_for_exactly_the_escrow_transfer_count() {
    let budget = AllocationBudget::new(32);
    let mut one = index_buffer::<[u8; 32]>(1, &budget).unwrap();
    one.try_push([1; 32]).unwrap();
    assert!(one.try_push([2; 32]).is_err());
    assert!(matches!(
        index_buffer::<[u8; 32]>(1, &budget),
        Err(SccpRestoreError::Admission(_))
    ));
    drop(one);
    assert!(index_buffer::<[u8; 32]>(1, &budget).is_ok());
    assert!(index_buffer::<[u8; 32]>(0, &AllocationBudget::new(0)).is_ok());
}

#[test]
fn historical_payouts_must_be_face_or_the_original_per_claim_entitlement() {
    for (payout, priced, valid) in [
        (3, false, true),
        (2, false, false),
        (3, true, true),
        (1, true, true),
        (2, true, false),
        (0, true, false),
    ] {
        let mut world = World::default();
        let mut block = world.block();
        block.sccp_routes.insert(NET, route());
        let (id, claim) = burn(
            1,
            Inbound::Released(SccpInboundSettledV1 { height: 3, payout }),
        );
        block.sccp_inbound_messages.insert(id, claim);
        if priced {
            price(&mut block);
        }
        block.commit();
        world.block().commit();
        assert_eq!(
            check(&mut world).is_ok(),
            valid,
            "payout={payout} priced={priced}"
        );
    }
}
