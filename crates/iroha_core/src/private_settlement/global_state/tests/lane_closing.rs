//! Finalize after a participant lane starts closing, and the retirement hold that keeps the
//! lane's exact incarnation until the bundle registered on it resolves or expires.

use super::{
    state_machine_fixture::{fixture_node, header},
    *,
};
use crate::{
    private_settlement::protocol::private_settlement_registered_incarnations_v1,
    state::StateTransaction,
};
use std::collections::BTreeSet;

fn registered_incarnations(tx: &StateTransaction<'_, '_>) -> BTreeSet<Hash> {
    private_settlement_registered_incarnations_v1(
        &tx.world.private_settlement_staged_locks,
        &tx.world.private_settlement_lock_counts,
    )
}

/// Register admitted the bundle while every lane was open. A lane that starts closing
/// afterwards admits no new anchor, yet Finalize continues the registered bundle on its exact
/// incarnation; the lane step holds that incarnation until Finalize, Abort or expiry releases
/// the bundle. Without the incarnation, Finalize refuses and expiry still releases.
#[test]
fn finalize_continues_on_a_closing_lane_while_its_incarnation_is_held() {
    let (mut private_state, receipt, sidecar_fixture) = fixture();
    let receipt = recertify_receipt_with_validator_keys(receipt, &sidecar_fixture.validator_keys);
    register_receipt_prepare(&mut private_state, &receipt)
        .expect("register the exact certified Prepare locks");
    let barrier = prepare_barrier_from_receipt_v1(&receipt).expect("registered barrier");
    let state = fixture_node(private_state, &barrier, &sidecar_fixture.validator_keys);
    let route = receipt.manifest.legs[0].route;
    let closing = receipt.manifest.authority_context_height + 5;
    assert!(closing < receipt.finalized_height);
    {
        let mut block = state.block(header(receipt.finalized_height));
        {
            let record = block
                .world
                .sumeragi_lanes
                .get_mut()
                .lane_mut(route.lane_id)
                .expect("participant lane");
            record.closing = Some(closing);
            assert!(!record.admits_anchor(receipt.finalized_height - 1));
            assert!(
                record
                    .retirement_height()
                    .is_some_and(|retirement| retirement < receipt.manifest.expiry_height),
                "without the hold the lane would retire before the bundle expires"
            );
        }
        {
            let mut tx = block.transaction();
            let held = registered_incarnations(&tx);
            assert!(
                receipt
                    .manifest
                    .legs
                    .iter()
                    .all(|leg| held.contains(&leg.route.lane_incarnation)),
                "a registered bundle holds every incarnation it names"
            );
            assert_eq!(
                tx.apply_private_settlement_receipt_v1(receipt.clone()),
                Ok(PrivateSettlementGlobalStateOutcomeV1::Applied),
                "Finalize continues the bundle registered on a closing lane"
            );
            assert!(
                registered_incarnations(&tx).is_empty(),
                "Finalize ends the hold"
            );
        }
        // Once the incarnation is gone, Finalize has no committee record to apply against.
        block
            .world
            .sumeragi_lanes
            .get_mut()
            .lanes
            .retain(|record| record.lane != route.lane_id);
        let mut tx = block.transaction();
        assert_eq!(
            tx.apply_private_settlement_receipt_v1(receipt.clone()),
            Err(PrivateSettlementGlobalStateErrorV1::Capability)
        );
        assert!(registered_incarnations(&tx).contains(&route.lane_incarnation));
    }
    let mut expired = state.block(header(receipt.manifest.expiry_height + 1));
    assert!(
        registered_incarnations(&expired.transaction()).is_empty(),
        "expiry releases the bundle and ends the hold"
    );
}

/// A node fixture whose first participant lane closes, with or without the bundle registered,
/// and the height at which that lane is due to retire.
fn closing_lane_node(registered: bool) -> (crate::state::State, u64) {
    let (mut private_state, receipt, sidecar_fixture) = fixture();
    let receipt = recertify_receipt_with_validator_keys(receipt, &sidecar_fixture.validator_keys);
    if registered {
        register_receipt_prepare(&mut private_state, &receipt)
            .expect("register the exact certified Prepare locks");
    }
    let barrier = prepare_barrier_from_receipt_v1(&receipt).expect("registered barrier");
    let state = fixture_node(private_state, &barrier, &sidecar_fixture.validator_keys);
    let route = receipt.manifest.legs[0].route;
    let mut world = state.world.block();
    let record = world
        .sumeragi_lanes
        .get_mut()
        .lane_mut(route.lane_id)
        .expect("participant lane");
    record.closing = Some(receipt.manifest.authority_context_height + 5);
    let retirement = record.retirement_height().expect("a closing lane retires");
    world.commit();
    assert!(retirement < receipt.manifest.expiry_height);
    (state, retirement)
}

fn retirement_holds(world: &crate::state::World, height: u64) -> Result<(), String> {
    crate::state::validate_sumeragi_lane_retirement_holds(
        height,
        world.sumeragi_lanes.view().get(),
        &world.private_settlement_staged_locks.view(),
        &world.private_settlement_lock_counts.view(),
    )
}

/// The restore check keeps a lane record past its retirement height only while a registered
/// bundle of the same World holds its exact incarnation, the set the lane step read.
#[test]
fn a_lane_record_past_retirement_is_valid_only_while_a_bundle_holds_it() {
    for registered in [true, false] {
        let (state, retirement) = closing_lane_node(registered);
        assert!(
            retirement_holds(&state.world, retirement - 1).is_ok(),
            "not yet due"
        );
        assert_eq!(
            retirement_holds(&state.world, retirement).is_ok(),
            registered,
            "a record past retirement is valid only while a registered bundle holds it"
        );
    }
}

/// The same holds for a World decoded from its snapshot, as restore decodes it: the decoded
/// staged locks rebuild the lock index that names the holding bundles.
#[test]
fn a_restored_snapshot_keeps_a_lane_record_past_retirement_only_while_a_bundle_holds_it() {
    for registered in [true, false] {
        let (state, retirement) = closing_lane_node(registered);
        let restored = crate::state::deserialize::decode_world_component_for_testing(&state.world)
            .expect("decode the World component of the snapshot");
        assert_eq!(
            restored.sumeragi_lanes.view().get(),
            state.world.sumeragi_lanes.view().get()
        );
        assert_eq!(
            retirement_holds(&restored, retirement).is_ok(),
            registered,
            "the restored World refuses an unheld record past retirement"
        );
    }
}
