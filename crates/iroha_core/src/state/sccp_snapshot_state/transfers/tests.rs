//! Network-bound message and replay checks across two committed World images.
use super::*;
use crate::smartcontracts::isi::sccp::test_support::{authority, sample_route};
use iroha_data_model::sccp::{
    deployment::SccpDeploymentV1,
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

fn route_with_gap() -> SccpRouteV1 {
    let mut route = route();
    let mut later = route.revisions[&1];
    later.revision = 3;
    let SccpDeploymentV1::Evm(deployment) = &mut later.deployment else {
        unreachable!()
    };
    deployment.address[0] ^= 1;
    later.destination_word = later.deployment.destination_word();
    route.revisions.insert(3, later);
    route
}

pub(super) fn transfer(bounce: bool, status: Outbound) -> ([u8; 32], SccpOutboundMessageRecordV1) {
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
    burn_on(1, nonce, status)
}

fn burn_on(revision: u32, nonce: u64, status: Inbound) -> ([u8; 32], SccpInboundRecordV1) {
    let p = SccpTransferPayloadV1::inbound(NET, nonce, revision, 3, vec![0x44; 20], vec![0xfe])
        .unwrap();
    (
        p.message_id(DEFAULT_TEST_NETWORK_ID.as_bytes()).unwrap(),
        SccpInboundRecordV1 {
            network: NET,
            revision,
            payload: p.encode().unwrap(),
            source_locator: SccpSourceLocatorV1 {
                source_height: 1,
                block_hash: [1; 32],
                index_in_block: 0,
            },
            proven_at_height: 2,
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

fn check(world: &mut WorldData, height: u64) -> Result<(), SccpRestoreError> {
    check_burn_changes(&mut world.sccp_inbound_messages)?;
    validate_revision_obligations(&mut world.sccp_routes, &mut world.sccp_pending_counts, None)?;
    validate(world, &DEFAULT_TEST_NETWORK_ID, height, None)
}

#[test]
fn a_dense_nonce_index_must_follow_commitment_order() {
    for reversed in [false, true] {
        let mut world = World::default();
        let mut r = route();
        r.revisions.get_mut(&1).unwrap().next_outbound_nonce = 2;
        let word = r.revisions[&1].destination_word;
        world.sccp_routes.insert(NET, r);
        for index in [0_u32, 1] {
            let (_, mut row) = transfer(false, Outbound::Recorded);
            row.nonce = u64::from(index);
            row.commitment_index = if reversed { 1 - index } else { index };
            let mut p = SccpTransferPayloadV1::decode(&row.payload).unwrap();
            p.nonce = row.nonce;
            let id = p.message_id(DEFAULT_TEST_NETWORK_ID.as_bytes()).unwrap();
            row.payload = p.encode().unwrap();
            row.leaf = hashes::transfer_leaf(&id, &word);
            world.sccp_block_leaves.insert(
                (row.height, row.commitment_index),
                SccpLeafRefV1::transfer(id),
            );
            world.sccp_outbound_by_nonce.insert((NET, 1, row.nonce), id);
            world.sccp_outbound_messages.insert(id, row);
        }
        let world: &mut WorldData = &mut world;
        let result = check_outbox(
            ChainTip {
                network_id: &DEFAULT_TEST_NETWORK_ID,
                height: 3,
            },
            None,
            &world.sccp_routes.history(),
            &world.sccp_outbound_messages.history(),
            &world.sccp_outbound_by_nonce.history(),
            &world.sccp_block_leaves.history(),
            |_, _| false,
        );
        assert_eq!(result.is_ok(), !reversed);
    }
}

#[test]
fn only_a_test_operator_can_record_a_control_after_a_transfer() {
    use iroha_data_model::parameter::{Parameter, sccp_operator};
    use iroha_sccp::v1::control::{ControlLeafV1, TRACK_PARLIAMENT, control_leaf};
    for (reversed, operator, fast, valid) in [
        (false, false, false, true),
        (true, false, false, false),
        (true, true, false, true),
        (true, true, true, false),
    ] {
        let mut world = World::default();
        if operator {
            world
                .set_parameter_for_testing(Parameter::Custom(
                    sccp_operator::custom_parameter(&authority(3)).unwrap(),
                ))
                .unwrap();
        }
        let (id, mut message) = transfer(false, Outbound::Recorded);
        let height = message.height;
        let control_index = u32::from(reversed);
        message.commitment_index = 1 - control_index;
        let fields = ControlLeafV1 {
            route_revision: 1,
            control_nonce: 1,
            track: if fast {
                iroha_sccp::v1::control::TRACK_FAST_PAUSE
            } else {
                TRACK_PARLIAMENT
            },
            parliament_paused: 0,
            fast_pause_until_ms: if fast { 123 } else { 0 },
            certificate_id: [4; 32],
            effect_hash: [5; 32],
        };
        let control = control_leaf(
            DEFAULT_TEST_NETWORK_ID.as_bytes(),
            NET,
            &route().revisions[&1].destination_word,
            &fields,
        )
        .unwrap();
        let root = if reversed {
            hashes::node(&message.leaf, &control)
        } else {
            hashes::node(&control, &message.leaf)
        };
        world.sccp_control_messages.insert(
            (NET, 1, 1),
            SccpControlRecordV1 {
                height,
                commitment_index: control_index,
                leaf: control,
                track: fields.track,
                parliament_paused: false,
                fast_pause_until_ms: fields.fast_pause_until_ms,
                certificate_id: fields.certificate_id,
                effect_hash: fields.effect_hash,
            },
        );
        world
            .sccp_block_leaves
            .insert((height, control_index), SccpLeafRefV1::control(NET, 1, 1));
        world.sccp_block_leaves.insert(
            (height, message.commitment_index),
            SccpLeafRefV1::transfer(id),
        );
        world.sccp_outbound_messages.insert(id, message);
        world.sccp_block_commitments.insert(
            height,
            SccpBlockCommitmentV1 {
                root,
                message_count: 2,
                history_index: 0,
            },
        );
        let leaf = hashes::history_leaf(height, &root, 2);
        world.sccp_history_leaves.insert(0, (height, leaf));
        world
            .sccp_history
            .replace_current_preserving_predecessor(SccpHistoryStateV1 {
                size: 1,
                peaks: vec![leaf],
            });
        assert_eq!(
            super::super::history::validate(&mut world, height + 1).is_ok(),
            valid
        );
    }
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
        "before registration",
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
                        "before registration" => {
                            r.revisions.get_mut(&1).unwrap().registered_at_height = row.height + 1;
                        }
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
                check(&mut world, 3).is_ok(),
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
    for (prior, now, height, closed, valid) in [
        (Outbound::Recorded, DONE, 4, false, true),
        (Outbound::Recorded, DONE, 3, false, false),
        (Outbound::Recorded, DONE, 5, false, false),
        (Outbound::Recorded, HELD, 3, false, true),
        (Outbound::Recorded, HELD, 4, false, false),
        (HELD, retry, 4, true, true),
        (HELD, retry, 3, true, false),
        (HELD, changed, 4, false, false),
        (HELD, early, 4, false, false),
        (HELD, empty, 4, false, false),
        (HELD, Outbound::Recorded, 4, false, false),
        (DONE, HELD, 5, false, false),
        (DONE, DONE, 5, true, true),
        (DONE, DONE, 4, true, false),
        (HELD, DONE, 4, true, true),
        (Outbound::Recorded, HELD, 3, true, false),
        (Outbound::Recorded, DONE, 4, true, false),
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
            check(&mut world, height).is_ok(),
            valid,
            "{prior:?} → {now:?}, tip={height}, priced={closed}"
        );
    }
    let mut world = World::default();
    let mut block = world.block();
    let id = put_transfer(&mut block, false, DONE);
    block.commit();
    let mut block = world.block();
    block.sccp_outbound_messages.remove(id);
    block.commit();
    assert!(check(&mut world, 5).is_err());
}

#[test]
fn a_pending_frozen_void_requires_the_freeze_in_each_image() {
    let Outbound::Voided(proof) = HELD else {
        unreachable!()
    };
    let frozen = Outbound::Voided(SccpVoidStatusV1 {
        kind: SccpVoidKindV1::Frozen,
        ..proof
    });
    for (prior, was_frozen, now, is_frozen, valid) in [
        (Outbound::Recorded, false, frozen, false, false),
        (Outbound::Recorded, false, frozen, true, true),
        (frozen, false, frozen, true, false),
        (frozen, true, frozen, true, true),
        (frozen, false, DONE, true, false),
        (frozen, true, DONE, true, true),
    ] {
        let mut world = World::default();
        let mut block = world.block();
        let id = put_transfer(&mut block, false, prior);
        let mut r = route();
        let revision = r.revisions.get_mut(&1).unwrap();
        revision.next_outbound_nonce = 1;
        revision.destination_frozen = was_frozen;
        block.sccp_routes.insert(NET, r.clone());
        block.commit();

        let mut block = world.block();
        if prior != now {
            block
                .sccp_outbound_messages
                .insert(id, transfer(false, now).1);
        }
        r.revisions.get_mut(&1).unwrap().destination_frozen = is_frozen;
        block.sccp_routes.insert(NET, r);
        block.commit();
        let tip = if prior.is_recorded() { 3 } else { 4 };
        assert_eq!(
            check(&mut world, tip).is_ok(),
            valid,
            "{prior:?} ({was_frozen}) → {now:?} ({is_frozen})"
        );
    }
}

#[test]
fn a_previously_draining_revision_accepts_only_its_own_bounces() {
    for (activation, burn_revision, valid) in [
        (Activation::Bidirectional, None, true),
        (Activation::Paused, None, true),
        (Activation::InboundOnly, None, false),
        (Activation::InboundOnly, Some(1), true),
        (Activation::InboundOnly, Some(3), false),
        (Activation::Bidirectional, Some(3), true),
    ] {
        let mut world = World::default();
        let mut r = route_with_gap();
        for revision in r.revisions.values_mut() {
            revision.registered_at_height = 1;
        }
        r.revisions.get_mut(&1).unwrap().activation = activation;
        let mut block = world.block();
        block.sccp_routes.insert(NET, r.clone());
        block.commit();

        // The final activation alone cannot show whether an ordinary send
        // or a cross-revision bounce happened before the drain in this block.
        let mut block = world.block();
        let target = put_transfer(&mut block, burn_revision.is_some(), Outbound::Recorded);
        let revision = r.revisions.get_mut(&1).unwrap();
        revision.activation = Activation::InboundOnly;
        revision.next_outbound_nonce = 1;
        block.sccp_routes.insert(NET, r);
        if let Some(source) = burn_revision {
            let (id, row) = burn_on(
                source,
                1,
                Inbound::Bounced(SccpBounceStatusV1 {
                    bounce_message_id: target,
                    payout: 3,
                }),
            );
            block.sccp_inbound_messages.insert(id, row);
        }
        block.commit();
        assert_eq!(
            check(&mut world, 2).is_ok(),
            valid,
            "{activation:?}, burn on {burn_revision:?}"
        );
        if valid {
            world.block().commit();
            check(&mut world, 3).expect("retained transfers survive the drain");
        }
    }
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
                ChainTip {
                    network_id: &DEFAULT_TEST_NETWORK_ID,
                    height: 2,
                },
                &data.sccp_routes.history(),
                &data.sccp_outbound_messages.history(),
                &data.sccp_inbound_messages.history(),
                |_, _| None,
                1,
                &AllocationBudget::new(32),
            );
            assert_eq!(result.is_ok(), case == "valid", "{case}");
        }
        assert_eq!(check(&mut world, 2).is_ok(), case == "valid", "{case}");
        if case == "valid" {
            assert!(check(&mut world, 3).is_err(), "backdated bounce");
            world.block().commit();
            check(&mut world, 3).expect("both records predate this block");
        }
    }
}

#[test]
fn empty_deployments_still_bind_the_registration_block() {
    for (registered, retained, removed, height, valid) in [
        (0, false, false, 0, false),
        (2, false, false, 0, false),
        (2, false, false, 2, true),
        (2, false, false, 3, false),
        (3, false, false, 2, false),
        (2, true, false, 3, true),
        (2, true, false, 2, false),
        (2, true, true, 3, true),
        (2, true, true, 2, false),
    ] {
        let mut world = World::default();
        let mut r = sample_route(NET);
        r.escrow = sccp_xor_route_escrow_account_id_v1(&DEFAULT_TEST_NETWORK_ID, NET).unwrap();
        r.revisions.get_mut(&1).unwrap().registered_at_height = registered;
        let mut block = world.block();
        block.sccp_routes.insert(NET, r.clone());
        block.commit();
        if retained {
            let mut block = world.block();
            if removed {
                r.revisions.clear();
                block.sccp_routes.insert(NET, r);
            }
            block.commit();
        }
        assert_eq!(
            check(&mut world, height).is_ok(),
            valid,
            "{registered} {retained} {removed} {height}"
        );
    }
}

#[test]
fn registration_order_survives_gaps_and_removal_of_a_staged_revision() {
    for (first, third) in [(2, 2), (2, 5), (5, 2)] {
        for removed in [false, true] {
            let mut world = World::default();
            let mut r = route_with_gap();
            r.revisions.get_mut(&1).unwrap().registered_at_height = first;
            let staged = r.revisions.get_mut(&3).unwrap();
            staged.activation = Activation::Staged;
            staged.ever_activated = false;
            staged.registered_at_height = third;
            let mut block = world.block();
            block.sccp_routes.insert(NET, r.clone());
            block.commit();
            let mut block = world.block();
            if removed {
                r.revisions.remove(&3);
                block.sccp_routes.insert(NET, r);
            }
            block.commit();
            assert_eq!(
                check(&mut world, 6).is_ok(),
                first <= third,
                "{first} → {third}, removed={removed}"
            );
        }
    }
}

#[test]
fn a_removed_deployment_cannot_leave_a_reservation_before_genesis() {
    let mut world = World::default();
    check(&mut world, 0).expect("empty pre-genesis state");
    let mut r = route();
    let word = r.revisions.remove(&1).unwrap().destination_word;
    let mut block = world.block();
    block.sccp_routes.insert(NET, r);
    block.sccp_destination_words.insert(word, (NET, 1));
    block.commit();
    assert!(check(&mut world, 0).is_err());
    check(&mut world, 1).expect("registered and removed in the first block");
    world.block().commit();
    assert!(
        check(&mut world, 1).is_err(),
        "reservation already in parent"
    );
    check(&mut world, 2).expect("permanent reservation after removal");
}

#[test]
fn a_burn_cannot_hold_a_refund_reason_even_before_a_retry() {
    let paid = Inbound::Released(SccpInboundSettledV1 {
        height: 3,
        payout: 3,
    });
    for (prior, now, valid) in [
        (Reason::Held, Inbound::pending(Reason::Disabled), true),
        (Reason::Held, paid, true),
        (
            Reason::Held,
            Inbound::pending(Reason::RefundDeferred),
            false,
        ),
        (
            Reason::RefundDeferred,
            Inbound::pending(Reason::Held),
            false,
        ),
        (Reason::RefundDeferred, paid, false),
    ] {
        let mut world = World::default();
        let mut block = world.block();
        block.sccp_routes.insert(NET, route());
        let (id, mut row) = burn(1, Inbound::pending(prior));
        block.sccp_inbound_messages.insert(id, row.clone());
        block.commit();
        let mut block = world.block();
        row.status = now;
        block.sccp_inbound_messages.insert(id, row);
        block.commit();
        assert_eq!(check(&mut world, 3).is_ok(), valid, "{prior:?} → {now:?}");
    }
}

#[test]
fn a_burn_proof_belongs_to_its_first_block_even_when_settled_inline() {
    for (registered, proven, paid, valid) in [
        (2, 3, None, true),
        (2, 3, Some(3), true),
        (2, 3, Some(4), false),
        (2, 2, None, false),
        (2, 4, None, false),
        (4, 3, None, false),
    ] {
        let mut world = World::default();
        let mut block = world.block();
        let mut r = route();
        r.revisions.get_mut(&1).unwrap().registered_at_height = registered;
        block.sccp_routes.insert(NET, r);
        block.commit();
        let mut block = world.block();
        let status = paid.map_or(Inbound::pending(Reason::Held), |height| {
            Inbound::Released(SccpInboundSettledV1 { height, payout: 3 })
        });
        let (id, mut row) = burn(1, status);
        row.proven_at_height = proven;
        block.sccp_inbound_messages.insert(id, row);
        block.commit();
        assert_eq!(
            check(&mut world, 3).is_ok(),
            valid,
            "{registered} {proven} {paid:?}"
        );
        if valid {
            world.block().commit();
            check(&mut world, 4).expect("the proof survives an idle block");
            assert!(
                check(&mut world, 3).is_err(),
                "parent cannot contain a tip proof"
            );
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
            check(&mut world, 2).is_ok(),
            valid,
            "delay={delay}, priced={closed}"
        );
        if !valid {
            continue;
        }
        let mut block = world.block();
        *block.sccp_liability_clock.get_mut() = 10 + delay;
        block.commit();
        check(&mut world, 3).expect("aged unlock");
        let mut block = world.block();
        let mut settled = row.clone();
        settled.status = Inbound::Released(SccpInboundSettledV1 {
            height: 4,
            payout: 3,
        });
        block.sccp_inbound_messages.insert(id, settled);
        block.sccp_release_at.remove(hex::encode(id));
        block.commit();
        check(&mut world, 4).unwrap();
        assert!(check(&mut world, 3).is_err(), "future payout");
        assert!(check(&mut world, 5).is_err(), "backdated payout");
        let mut block = world.block();
        block.sccp_inbound_messages.insert(id, row);
        block.commit();
        assert!(check(&mut world, 5).is_err());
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
            check(&mut world, 4).is_ok(),
            valid,
            "payout={payout} priced={priced}"
        );
    }
}
