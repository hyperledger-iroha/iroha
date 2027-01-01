//! SCCP snapshot envelope current/undo conservation and malformed-state rejection.

use super::*;
use crate::smartcontracts::isi::sccp::test_support::{populate_every_sccp_map, sample_anchor};
use crate::state::deserialize::StateRestoreError;

fn encoded(world: &World) -> String {
    let mut out = String::new();
    serialize_envelope(world, &mut out);
    out
}

fn restore(text: &str, world: &mut World) -> Result<(), StateRestoreError> {
    let budget = world.sccp_committee_generations.allocation_budget().clone();
    json::from_json::<SnapshotSccpState>(text)?.restore(world, &budget, &DEFAULT_TEST_NETWORK_ID)
}

// Every constructor keeps the original finite-pool refusal. The first refusing owner
// can be a direct generation map, its decoded graph, or the remaining aggregate graph.
fn original_allocation_refusal(error: &StateRestoreError) -> &AllocationRefusal {
    match error {
        StateRestoreError::Admission(StateAdmissionError::Storage(
            StateStorageAdmissionError::World(mv::storage::AdmittedStorageError::Allocation(
                original,
            )),
        ))
        | StateRestoreError::Sccp(
            SccpRestoreError::Storage(mv::storage::AdmittedStorageError::Allocation(original))
            | SccpRestoreError::Admission(original)
            | SccpRestoreError::Generation(GenerationRecordError::Admission(original))
            | SccpRestoreError::LightClient(
                iroha_sccp::light_client::prepared::SccpLcAttemptErrorV1::Admission(original),
            ),
        ) => original,
        _ => panic!("original local allocation refusal must retain its type: {error:?}"),
    }
}

/// Return a World whose every SCCP map and cell holds a current value and an undo record.
pub fn sccp_world() -> World {
    populate_sccp_world(World::default())
}

/// Populate both SCCP cuts after the caller seeds explicit component parameters.
/// The caller's original parameter owner is preserved; no policy is inserted here.
pub fn populate_sccp_world(world: World) -> World {
    let budget = world.sccp_committee_generations.allocation_budget().clone();
    {
        let mut block = world.block();
        populate_every_sccp_map(&mut block, 1, &DEFAULT_TEST_NETWORK_ID, &budget);
        block.commit();
    }
    {
        let mut block = world.block();
        populate_every_sccp_map(&mut block, 2, &DEFAULT_TEST_NETWORK_ID, &budget);
        block.commit();
    }
    world
}

#[test]
fn every_sccp_member_is_serialized_in_field_order() {
    let text = encoded(&World::default());
    let value: json::Value = json::from_json(&text).expect("envelope JSON");
    let json::Value::Object(members) = &value else {
        panic!("the envelope is an object");
    };
    assert_eq!(
        members.len(),
        34,
        "one member per canonical SCCP world field"
    );
    let mut restored = World::default();
    restore(&text, &mut restored).expect("an empty envelope restores");
    assert_eq!(encoded(&restored), text);
}

fn refund_record(
    amount: u128,
    pending: bool,
) -> iroha_data_model::sccp::outbound::SccpOutboundMessageRecordV1 {
    use iroha_data_model::sccp::{
        inbound::SccpPendingReasonV1,
        outbound::{
            SccpOutboundMessageRecordV1, SccpOutboundStatusV1, SccpVoidKindV1, SccpVoidStatusV1,
        },
    };
    SccpOutboundMessageRecordV1 {
        network: SccpNetworkV1::EthereumMainnet,
        revision: 1,
        nonce: 0,
        height: 1,
        commitment_index: 0,
        deadline_ms: 1,
        sender: crate::smartcontracts::isi::sccp::test_support::authority(4),
        amount,
        payload: Vec::new(),
        leaf: [0; 32],
        status: SccpOutboundStatusV1::Voided(SccpVoidStatusV1 {
            kind: SccpVoidKindV1::Expired,
            proven_at_height: 2,
            refund_pending: pending.then_some(SccpPendingReasonV1::LiabilityShortfall),
        }),
    }
}

fn validate_risk_cuts(world: &mut WorldData) -> Result<(), SccpRestoreError> {
    let budget = world.sccp_committee_generations.allocation_budget().clone();
    validate_risk_deployments(
        &mut world.sccp_risk,
        &mut world.sccp_routes,
        &mut world.sccp_governance_revisions,
        &mut world.sccp_reconciliations,
        &world.sccp_liability_clock,
        &mut world.sccp_committee_generations,
        &world.sccp_committee_current,
    )?;
    validate_pending_inbound(
        &mut world.sccp_inbound_messages,
        &mut world.sccp_outbound_messages,
        &mut world.sccp_risk,
        &mut world.sccp_release_at,
        &budget,
    )
}

#[test]
fn sccp_rotation_restore_requires_original_successor_and_monotone_progress() {
    use crate::smartcontracts::isi::sccp::test_support::{
        sample_generation_at, sample_pin, sample_route,
    };
    use iroha_data_model::sccp::risk::{SccpRiskV1, risk_key};

    let network = SccpNetworkV1::EthereumMainnet;
    let id = risk_key(network, 1);
    let generation = sample_generation_at(2, 42);
    let pin = sample_pin(&generation);
    let proof = SccpRiskV1 {
        rotation_client_revision: 1,
        proven_rotation: Some(pin),
        ..SccpRiskV1::default()
    };
    let mut world = World::default();
    let budget = world.sccp_committee_generations.allocation_budget().clone();
    let mut block = world.block();
    block.sccp_routes.insert(network, sample_route(network));
    block
        .sccp_governance_revisions
        .insert(SccpGovernanceSubjectV1::LightClient(network), 1);
    *block.sccp_committee_current.get_mut() = 2;
    block
        .sccp_committee_generations
        .try_insert_admitted(
            2,
            RetainedSccpGeneration::admit(&generation, &budget).unwrap(),
        )
        .unwrap();
    block.sccp_risk.insert(id, proof);
    block.commit();
    assert!(
        validate_risk_cuts(&mut world).is_err(),
        "a new generation cannot authenticate itself"
    );

    world.block().commit();
    validate_risk_cuts(&mut world).expect("retained native generation");
    // Both generations use the same committee. A retained resync or a
    // manufactured change of keys cannot explain this proven rotation.
    let mut outgoing = sample_generation_at(1, 1);
    outgoing.end = Some(iroha_data_model::sccp::generation::SccpGenerationEndV1 {
        end_height: pin.start_height - 1,
        end_timestamp_ms: generation.start_timestamp_ms,
        next_committee_root: pin.committee_root,
        successor_validity_ms: generation.validity_ms,
    });
    let mut modified = generation.clone();
    modified.cause = iroha_data_model::sccp::generation::SccpGenerationCauseV1::KeyChange;
    let mut block = world.block();
    for record in [&outgoing, &modified] {
        block
            .sccp_committee_generations
            .try_insert_admitted(
                record.generation,
                RetainedSccpGeneration::admit(record, &budget).unwrap(),
            )
            .unwrap();
    }
    block.commit();
    assert!(
        validate_risk_cuts(&mut world).is_err(),
        "wrong handoff cause"
    );
    let mut block = world.block();
    block
        .sccp_committee_generations
        .try_insert_admitted(
            2,
            RetainedSccpGeneration::admit(&generation, &budget).unwrap(),
        )
        .unwrap();
    block.commit();
    assert!(validate_risk_cuts(&mut world).is_err(), "wrong prior cause");
    world.block().commit();
    validate_risk_cuts(&mut world).expect("same-root heartbeat");
    for (hash, start, deadline) in [
        ([5; 32], pin.start_height, pin.until_ms),
        (pin.committee_root, pin.start_height + 1, pin.until_ms),
        (pin.committee_root, pin.start_height, pin.until_ms + 1),
        (
            pin.committee_root,
            pin.start_height,
            generation.validity_ms - 1,
        ),
    ] {
        let mut other = pin;
        other.committee_root = hash;
        other.start_height = start;
        other.until_ms = deadline;
        let mut block = world.block();
        block.sccp_risk.insert(
            id,
            SccpRiskV1 {
                proven_rotation: Some(other),
                ..proof
            },
        );
        block.commit();
        world.block().commit();
        assert!(
            validate_risk_cuts(&mut world).is_err(),
            "conflicting retained successor"
        );
        let mut block = world.block();
        block.sccp_risk.insert(id, proof);
        block.commit();
        assert!(
            validate_risk_cuts(&mut world).is_err(),
            "conflicting predecessor"
        );
        world.block().commit();
        validate_risk_cuts(&mut world).unwrap();
    }
    let mut earlier = pin;
    earlier.until_ms -= 1;
    let mut block = world.block();
    block.sccp_risk.insert(
        id,
        SccpRiskV1 {
            proven_rotation: Some(earlier),
            ..proof
        },
    );
    block.commit();
    assert!(
        validate_risk_cuts(&mut world).is_err(),
        "one verifier cannot rewrite an installation"
    );
    world.block().commit();
    validate_risk_cuts(&mut world).expect("destination skew may shorten the native deadline");
    // Once the original generation is pruned, its historical pin may stay
    // recorded. It cannot be acquired anew from either surviving image.
    let mut block = world.block();
    let next = sample_generation_at(3, 43);
    block
        .sccp_committee_generations
        .try_insert_admitted(3, RetainedSccpGeneration::admit(&next, &budget).unwrap())
        .unwrap();
    *block.sccp_committee_current.get_mut() = 3;
    block
        .sccp_committee_generations
        .try_remove_admitted(2)
        .unwrap();
    block.commit();
    validate_risk_cuts(&mut world).unwrap();
    world.block().commit();
    validate_risk_cuts(&mut world).expect("stale evidence after pruning");
    let mut block = world.block();
    block
        .sccp_governance_revisions
        .insert(SccpGovernanceSubjectV1::LightClient(network), 2);
    block.sccp_risk.insert(
        id,
        SccpRiskV1 {
            rotation_client_revision: 2,
            ..proof
        },
    );
    block.commit();
    assert!(
        validate_risk_cuts(&mut world).is_err(),
        "missing handoff at reauthentication"
    );
    let mut block = world.block();
    block.sccp_risk.insert(id, SccpRiskV1::default());
    block.commit();
    assert!(
        validate_risk_cuts(&mut world).is_err(),
        "lost progress on a retained deployment"
    );
}

#[test]
fn risk_snapshot_binds_frozen_void_to_the_deployment_and_client_in_each_cut() {
    use iroha_data_model::sccp::{
        registry::SccpRouteActivationV1,
        risk::{SccpRiskV1, risk_key},
    };
    let network = SccpNetworkV1::EthereumMainnet;
    let subject = SccpGovernanceSubjectV1::LightClient(network);
    for (frozen, proof, valid) in [
        (false, 1, false),
        (true, 3, false),
        (true, 2, true),
        (true, 1, true),
        (true, 0, true),
    ] {
        let mut world = World::default();
        let mut route = crate::smartcontracts::isi::sccp::test_support::sample_route(network);
        let revision = route.revisions.get_mut(&1).unwrap();
        revision.activation = SccpRouteActivationV1::InboundOnly;
        revision.ever_activated = true;
        revision.destination_frozen = frozen;
        let mut block = world.block();
        block.sccp_routes.insert(network, route.clone());
        block.sccp_governance_revisions.insert(subject, 2);
        block.sccp_risk.insert(
            risk_key(network, 1),
            SccpRiskV1 {
                frozen_void_client_revision: proof,
                ..SccpRiskV1::default()
            },
        );
        block.commit();
        assert_eq!(validate_risk_cuts(&mut world).is_ok(), valid, "current");
        // Neither a later freeze nor a later client may validate a corrupt predecessor.
        route.revisions.get_mut(&1).unwrap().destination_frozen = true;
        let mut block = world.block();
        block.sccp_routes.insert(network, route);
        block.sccp_governance_revisions.insert(subject, 3);
        block.commit();
        assert_eq!(validate_risk_cuts(&mut world).is_ok(), valid, "undo");
        world.block().commit();
        validate_risk_cuts(&mut world).expect("stale or absent proof awaits re-verification");
    }
}

#[test]
fn risk_snapshot_binds_grace_and_first_pricing_to_the_parent_client() {
    use iroha_data_model::sccp::{
        light_client::SccpLcPointV1,
        params::SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1 as GRACE,
        reconciliation::{SccpReconciliationRatioV1, SccpReconciliationStateV1},
        risk::{SccpProofWindowV1, SccpRiskV1, risk_key},
    };
    let key = (SccpNetworkV1::EthereumMainnet, 1);
    let id = risk_key(key.0, key.1);
    let subject = SccpGovernanceSubjectV1::LightClient(key.0);
    let now = 1 + GRACE;
    let row = |light_client_revision, start_lc| SccpRiskV1 {
        proof_window: Some(SccpProofWindowV1 {
            source: SccpLcPointV1 {
                source_height: 3,
                block_hash: [4; 32],
                source_time_ms: now,
            },
            light_client_revision,
            start_lc,
            window_ms: GRACE,
            refund_shortfall: None,
        }),
        ..SccpRiskV1::default()
    };
    let open = SccpReconciliationStateV1 {
        opened_at_ms: 1,
        closes_at_ms: now + GRACE,
        forged_supply: 0,
        rho: None,
        settled_face: 0,
    };
    let with_open_window = |parent| {
        world_with(|block| {
            block.sccp_routes.insert(
                key.0,
                crate::smartcontracts::isi::sccp::test_support::sample_route(key.0),
            );
            block.sccp_governance_revisions.insert(subject, parent);
            *block.sccp_liability_clock.get_mut() = now - 1;
            block.sccp_risk.insert(id, row(1, 1));
            block
                .sccp_reconciliations
                .try_insert_admitted(key, open)
                .unwrap();
        })
    };
    // Both cases end with client two. Only a replacement after G2a
    // allows a window bound to client one to close in this block.
    for parent in [1, 2] {
        let mut world = with_open_window(parent);
        let mut block = world.block();
        *block.sccp_liability_clock.get_mut() = now;
        block.sccp_governance_revisions.insert(subject, 2);
        block
            .sccp_reconciliations
            .try_insert_admitted(
                key,
                SccpReconciliationStateV1 {
                    rho: Some(SccpReconciliationRatioV1 {
                        backing: 0,
                        denominator: 1,
                    }),
                    ..open
                },
            )
            .unwrap();
        block.commit();
        assert_eq!(validate_risk_cuts(&mut world).is_ok(), parent == 1);
        if parent == 1 {
            world.block().commit();
            validate_risk_cuts(&mut world).expect("later replacement preserves an old price");
        }
    }
    for (parent, revision, start, valid) in [
        (2, 1, 1, true),        // still waiting for a due check
        (2, 1, now, true),      // unavailable client restarts grace
        (2, 1, now - 1, false), // retries use the executing clock
        (2, 2, 1, false),       // replacement cannot inherit elapsed grace
        (2, 2, now, true),
        (1, 2, now, false), // replacement occurred after G2a
    ] {
        let mut world = with_open_window(parent);
        let mut block = world.block();
        *block.sccp_liability_clock.get_mut() = now;
        block.sccp_governance_revisions.insert(subject, 2);
        block.sccp_risk.insert(id, row(revision, start));
        block.commit();
        assert_eq!(
            validate_risk_cuts(&mut world).is_ok(),
            valid,
            "{parent} -> {revision}, {start}"
        );
    }
}

#[test]
fn risk_snapshot_matches_the_release_cap_and_original_clock_in_both_cuts() {
    use crate::smartcontracts::isi::sccp::risk::DAY_MS;
    use iroha_data_model::sccp::{
        light_client::SccpLcPointV1,
        risk::{SccpProofWindowV1, SccpRiskV1, risk_key},
    };
    let network = SccpNetworkV1::EthereumMainnet;
    let subject = SccpGovernanceSubjectV1::LightClient(network);
    let key = risk_key(network, 1);
    let mut route = crate::smartcontracts::isi::sccp::test_support::sample_route(network);
    route.revisions.get_mut(&1).unwrap().max_wrapped_supply = 10;
    let exact = SccpRiskV1 {
        release_day: 1,
        released_today: 7,
        released_previous: 3,
        ..SccpRiskV1::default()
    };
    let window = SccpProofWindowV1 {
        source: SccpLcPointV1 {
            source_height: 3,
            block_hash: [4; 32],
            source_time_ms: DAY_MS + 1,
        },
        light_client_revision: 1,
        start_lc: DAY_MS,
        window_ms: DAY_MS,
        refund_shortfall: None,
    };
    for bad in [
        SccpRiskV1 {
            released_today: 8,
            ..exact
        },
        SccpRiskV1 {
            released_today: u128::MAX,
            ..exact
        },
        SccpRiskV1 {
            release_day: 0,
            ..exact
        },
        SccpRiskV1 {
            release_day: 2,
            ..exact
        },
        SccpRiskV1 {
            proof_window: Some(SccpProofWindowV1 {
                light_client_revision: 0,
                ..window
            }),
            ..exact
        },
        SccpRiskV1 {
            proof_window: Some(SccpProofWindowV1 {
                light_client_revision: 2,
                ..window
            }),
            ..exact
        },
        SccpRiskV1 {
            proof_window: Some(SccpProofWindowV1 {
                start_lc: DAY_MS + 1,
                ..window
            }),
            ..exact
        },
    ] {
        let mut world = world_with(|block| {
            block.sccp_routes.insert(network, route.clone());
            block.sccp_governance_revisions.insert(subject, 1);
            *block.sccp_liability_clock.get_mut() = DAY_MS;
            block.sccp_risk.insert(key, bad);
        });
        assert!(validate_risk_cuts(&mut world).is_err(), "current {bad:?}");
        let mut block = world.block();
        block.sccp_risk.insert(key, exact);
        block.sccp_governance_revisions.insert(subject, 2);
        *block.sccp_liability_clock.get_mut() = 2 * DAY_MS;
        block.commit();
        assert!(
            validate_risk_cuts(&mut world).is_err(),
            "predecessor {bad:?}"
        );
        world.block().commit();
        validate_risk_cuts(&mut world).expect("retained counters may be from an earlier day");
    }
}

fn held_burn(
    network: SccpNetworkV1,
    amount: u128,
) -> iroha_data_model::sccp::inbound::SccpInboundRecordV1 {
    use iroha_data_model::sccp::inbound::{
        SccpInboundRecordV1, SccpInboundStatusV1, SccpPendingReasonV1, SccpSourceLocatorV1,
    };
    use iroha_sccp::v1::payload::SccpTransferPayloadV1;
    SccpInboundRecordV1 {
        network,
        revision: 1,
        payload: SccpTransferPayloadV1::inbound(network, 1, 1, amount, vec![0x44; 20], vec![0xFE])
            .unwrap()
            .encode()
            .unwrap(),
        source_locator: SccpSourceLocatorV1 {
            source_height: 1,
            block_hash: [1; 32],
            index_in_block: 0,
        },
        proven_at_height: 1,
        fee_due: 0,
        status: SccpInboundStatusV1::pending(SccpPendingReasonV1::Held),
    }
}

#[test]
fn installed_risk_tables_restore_with_the_original_pending_claim() {
    use crate::{
        kura::Kura,
        query::store::LiveQueryStore,
        runtime::{activate_additions_for_testing, catalog::additions::SCCP_RISK},
        smartcontracts::isi::sccp::{risk::DAY_MS, test_support::sample_route},
        state::deserialize::decode_sccp_projection_for_testing,
    };
    use iroha_data_model::sccp::{
        inbound::{SccpInboundSettledV1, SccpInboundStatusV1},
        registry::SccpRouteActivationV1,
        risk::{SccpRiskV1, risk_key},
    };
    let network = SccpNetworkV1::EthereumMainnet;
    let pair = (network, 1);
    let key = risk_key(network, 1);
    for (paid, booked, wrong_id) in [
        (3_u128, 3_u128, false),
        (3, 2, false),
        (2, 2, false),
        (3, 3, true),
    ] {
        let world = World::default();
        activate_additions_for_testing(&world, SCCP_RISK.module).unwrap();
        let mut route = sample_route(network);
        let revision = route.revisions.get_mut(&1).unwrap();
        revision.activation = SccpRouteActivationV1::InboundOnly;
        revision.ever_activated = true;
        revision.liability = 3;
        route.escrow = iroha_data_model::sccp::escrow::sccp_network_escrow_account_id_v1(
            &DEFAULT_TEST_NETWORK_ID,
            network,
        )
        .unwrap();
        let mut claim = held_burn(network, 3);
        claim.proven_at_height = revision.registered_at_height;
        let mut id = iroha_sccp::v1::payload::SccpTransferPayloadV1::decode(&claim.payload)
            .unwrap()
            .message_id(DEFAULT_TEST_NETWORK_ID.as_bytes())
            .unwrap();
        // Change the key in both images and in the unlock index while
        // preserving the amount, the settlement and both daily buckets.
        id[0] ^= u8::from(wrong_id);
        let mut parent = world.block();
        parent
            .sccp_destination_words
            .insert(route.revisions[&1].destination_word, pair);
        parent.sccp_routes.insert(network, route.clone());
        parent.sccp_pending_counts.insert(pair, (1, 0));
        parent.sccp_inbound_messages.insert(id, claim.clone());
        parent.sccp_release_at.insert(hex::encode(id), DAY_MS);
        parent.sccp_risk.insert(
            key,
            SccpRiskV1 {
                pending_inbound_amount: 3,
                ..SccpRiskV1::default()
            },
        );
        parent.commit();

        let mut current = world.block();
        *current.sccp_liability_clock.get_mut() = DAY_MS;
        route.revisions.get_mut(&1).unwrap().liability = 0;
        current.sccp_routes.insert(network, route);
        current.sccp_pending_counts.remove(pair);
        claim.status = SccpInboundStatusV1::Released(SccpInboundSettledV1 {
            height: 3,
            payout: paid,
        });
        current.sccp_inbound_messages.insert(id, claim);
        current.sccp_release_at.remove(hex::encode(id));
        current.sccp_risk.insert(
            key,
            SccpRiskV1 {
                release_day: 1,
                released_today: booked,
                ..SccpRiskV1::default()
            },
        );
        current.commit();

        // The two governed tables and the core envelope have different snapshot
        // owners. Decode both at the actual release height, without claiming
        // that this component fixture has certified native history.
        let state = State::try_new(
            world.sccp_committee_generations.allocation_budget().clone(),
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
            #[cfg(feature = "telemetry")]
            Default::default(),
        )
        .expect("initialize the snapshot owner without modifying either cut");
        let snapshot = json::to_json(&state).unwrap();
        let result =
            decode_sccp_projection_for_testing(&snapshot, 3, &state.ivm_execution_budget());
        if wrong_id {
            let error = result
                .err()
                .expect("a different replay key must fail restore");
            assert!(error.to_string().contains("burn identity"), "{error}");
            continue;
        }
        if booked != 3 {
            let error = result
                .err()
                .expect("understating the bucket or both the payout and bucket must fail restore");
            assert!(
                error.to_string().contains("gross release history"),
                "{error}"
            );
            continue;
        }
        let restored = result.expect("matching risk and settlement history");
        assert_eq!(
            restored.sccp_risk.view().get(&key).unwrap().released_today,
            3
        );
        let prior = restored.block_and_revert();
        assert_eq!(prior.sccp_pending_counts.get(&pair), Some(&(1, 0)));
        assert_eq!(prior.sccp_release_at.get(&hex::encode(id)), Some(&DAY_MS));
        assert_eq!(prior.sccp_risk.get(&key).unwrap().pending_inbound_amount, 3);
        assert!(
            prior
                .sccp_inbound_messages
                .get(&id)
                .unwrap()
                .status
                .is_pending()
        );
    }
}

#[test]
fn risk_snapshot_checks_exact_face_deadline_and_unlock_ids_in_both_cuts() {
    use crate::smartcontracts::isi::sccp::test_support::{sample_generation_at, sample_pin};
    use iroha_data_model::sccp::{
        deployment::SccpCommitteePinV1,
        risk::{SccpRiskV1, risk_key},
    };
    let network = SccpNetworkV1::EthereumMainnet;
    let key = risk_key(network, 1);
    let id = [0xAB; 32];
    let pending = held_burn(network, 3);
    let generation = sample_generation_at(2, 2);
    let rotation = sample_pin(&generation);
    // The native successor must already be committed when its first proof arrives.
    let with_successor = || {
        let world = World::default();
        let budget = world.sccp_committee_generations.allocation_budget().clone();
        let mut block = world.block();
        *block.sccp_committee_current.get_mut() = generation.generation;
        block
            .sccp_committee_generations
            .try_insert_admitted(
                generation.generation,
                RetainedSccpGeneration::admit(&generation, &budget).unwrap(),
            )
            .unwrap();
        block.commit();
        world
    };
    let exact = SccpRiskV1 {
        pending_inbound_amount: 3,
        latest_deadline_ms: 1,
        proven_rotation: Some(rotation),
        rotation_client_revision: 1,
        ..SccpRiskV1::default()
    };
    let validate = validate_risk_cuts;
    let malformed_rotations = [
        SccpCommitteePinV1 {
            generation: 1,
            ..rotation
        },
        SccpCommitteePinV1 {
            start_height: 1,
            ..rotation
        },
        SccpCommitteePinV1 {
            committee_root: [0; 32],
            ..rotation
        },
        SccpCommitteePinV1 {
            until_ms: 0,
            ..rotation
        },
    ]
    .map(|pin| {
        (
            SccpRiskV1 {
                proven_rotation: Some(pin),
                ..exact
            },
            hex::encode(id),
        )
    });
    for (counter, unlock) in [
        (
            SccpRiskV1 {
                pending_inbound_amount: 1,
                ..exact
            },
            hex::encode(id),
        ),
        (
            SccpRiskV1 {
                latest_deadline_ms: 2,
                ..exact
            },
            hex::encode(id),
        ),
        (
            SccpRiskV1 {
                proven_rotation: None,
                ..exact
            },
            hex::encode(id),
        ),
        (
            SccpRiskV1 {
                rotation_client_revision: 0,
                ..exact
            },
            hex::encode(id),
        ),
        (
            SccpRiskV1 {
                rotation_client_revision: 2,
                ..exact
            },
            hex::encode(id),
        ),
        (exact, hex::encode_upper(id)),
        (exact, hex::encode([0xAC; 32])),
    ]
    .into_iter()
    .chain(malformed_rotations)
    {
        let mut world = with_successor();
        let mut block = world.block();
        block.sccp_inbound_messages.insert(id, pending.clone());
        block
            .sccp_outbound_messages
            .insert([2; 32], refund_record(1, false));
        block.sccp_routes.insert(
            network,
            crate::smartcontracts::isi::sccp::test_support::sample_route(network),
        );
        block
            .sccp_governance_revisions
            .insert(SccpGovernanceSubjectV1::LightClient(network), 1);
        block.sccp_risk.insert(key, exact);
        block.sccp_release_at.insert(hex::encode(id), 100);
        block.commit();
        validate(&mut world).expect("a staged deployment may already have a proven rotation");

        let mut block = world.block();
        block.sccp_risk.insert(key, counter);
        block.sccp_release_at.remove(hex::encode(id));
        block.sccp_release_at.insert(unlock.clone(), 100);
        block.commit();
        assert!(validate(&mut world).is_err(), "malformed current");

        let mut block = world.block();
        block.sccp_risk.insert(key, exact);
        // A new client revision cannot cure a future-version proof in the undo image.
        block
            .sccp_governance_revisions
            .insert(SccpGovernanceSubjectV1::LightClient(network), 2);
        block.sccp_release_at.remove(unlock);
        block.sccp_release_at.insert(hex::encode(id), 100);
        block.commit();
        assert!(validate(&mut world).is_err(), "malformed undo");
        world.block().commit();
        validate(&mut world).expect("a stale pin may remain after a client change");
    }

    let mut changed_unlock = world_with(|block| {
        block.sccp_inbound_messages.insert(id, pending.clone());
        block.sccp_routes.insert(
            network,
            crate::smartcontracts::isi::sccp::test_support::sample_route(network),
        );
        block.sccp_risk.insert(
            key,
            SccpRiskV1 {
                pending_inbound_amount: 3,
                ..SccpRiskV1::default()
            },
        );
        block.sccp_release_at.insert(hex::encode(id), 100);
    });
    validate(&mut changed_unlock).unwrap();
    let mut block = changed_unlock.block();
    block.sccp_release_at.insert(hex::encode(id), 1);
    block.commit();
    assert!(
        validate(&mut changed_unlock).is_err(),
        "an enrolled claim cannot move its unlock"
    );

    // Removal of a never-activated deployment must discard its installation proof
    // in the same transaction. The predecessor still has the original deployment.
    let mut world = with_successor();
    let mut block = world.block();
    block.sccp_routes.insert(
        network,
        crate::smartcontracts::isi::sccp::test_support::sample_route(network),
    );
    block
        .sccp_governance_revisions
        .insert(SccpGovernanceSubjectV1::LightClient(network), 1);
    block.sccp_risk.insert(
        key,
        SccpRiskV1 {
            proven_rotation: Some(rotation),
            rotation_client_revision: 1,
            ..SccpRiskV1::default()
        },
    );
    block.commit();
    validate(&mut world).expect("installation before activation");
    let mut block = world.block();
    block.sccp_routes.remove(network);
    block.commit();
    assert!(validate(&mut world).is_err(), "orphaned rotation");
    let mut block = world.block();
    block.sccp_risk.remove(key);
    block.commit();
    assert!(validate(&mut world).is_err(), "orphaned undo rotation");
    world.block().commit();
    validate(&mut world).expect("no outstanding installation");
}

#[test]
fn waiting_claims_and_refunds_merge_in_key_order() {
    let ids = |seeds: &[u8]| seeds.iter().map(|seed| [*seed; 32]).collect::<Vec<_>>();
    for (claims, refunds) in [
        (&[1, 4, 5][..], &[2, 3][..]),
        (&[][..], &[1, 2, 3, 4, 5][..]),
        (&[1, 2, 3, 4, 5][..], &[][..]),
    ] {
        let both = merged(ids(claims).into_iter(), ids(refunds).into_iter());
        assert_eq!(both.collect::<Vec<_>>(), ids(&[1, 2, 3, 4, 5]));
    }
}

fn replay_releases(world: &mut WorldData, lc: u64) -> Result<(), SccpRestoreError> {
    let budget = world.sccp_committee_generations.allocation_budget().clone();
    transfers::check_burn_changes(&mut world.sccp_inbound_messages)?;
    validate_release_history(
        &mut world.sccp_inbound_messages,
        &mut world.sccp_outbound_messages,
        &mut world.sccp_risk,
        &mut world.sccp_reconciliations,
        &mut world.sccp_routes,
        &mut world.sccp_release_at,
        lc,
        &budget,
    )
}

#[test]
fn restore_replays_actual_discharges_without_refreshing_idle_buckets() {
    use crate::smartcontracts::isi::sccp::risk::DAY_MS;
    use crate::smartcontracts::isi::sccp::test_support::sample_route;
    use iroha_data_model::sccp::{
        inbound::{SccpBounceStatusV1, SccpInboundSettledV1, SccpInboundStatusV1 as Status},
        risk::{SccpRiskV1, risk_key},
    };
    let network = SccpNetworkV1::EthereumMainnet;
    let key = risk_key(network, 1);
    let old = SccpRiskV1 {
        release_day: 1,
        released_today: 7,
        released_previous: 3,
        ..SccpRiskV1::default()
    };
    let check = |world: &mut WorldData, day: u64| replay_releases(world, day * DAY_MS);

    for (day, today, previous) in [(1, 13, 3), (2, 6, 7), (4, 6, 0)] {
        for corrupt in [
            None,
            Some("today"),
            Some("previous"),
            Some("missing"),
            Some("identity"),
            Some("fee"),
            Some("source"),
        ] {
            let mut world = World::default();
            let mut block = world.block();
            let mut second = held_burn(network, 2);
            second.fee_due = 1;
            block
                .sccp_inbound_messages
                .insert([1; 32], held_burn(network, 1));
            block.sccp_inbound_messages.insert([2; 32], second);
            for id in [[1; 32], [2; 32]] {
                block.sccp_release_at.insert(hex::encode(id), DAY_MS);
            }
            block.sccp_routes.insert(network, sample_route(network));
            block.sccp_risk.insert(key, old);
            block.commit();
            let mut block = world.block();
            let mut first = block.sccp_inbound_messages.get(&[1; 32]).unwrap().clone();
            let mut second = block.sccp_inbound_messages.get(&[2; 32]).unwrap().clone();
            let mut third = held_burn(network, 3);
            if corrupt == Some("source") {
                third.payload = held_burn(SccpNetworkV1::BscMainnet, 3).payload;
            }
            if corrupt == Some("fee") {
                second.fee_due = 0;
            }
            if corrupt == Some("identity") {
                first.payload.push(0);
            }
            first.status = Status::Released(SccpInboundSettledV1 {
                height: 3,
                payout: 1,
            });
            second.status = Status::Stranded(SccpInboundSettledV1 {
                height: 3,
                payout: 2,
            });
            third.status = Status::Bounced(SccpBounceStatusV1 {
                bounce_message_id: [9; 32],
                payout: 3,
            });
            block.sccp_inbound_messages.insert([1; 32], first);
            block.sccp_inbound_messages.insert([2; 32], second);
            block.sccp_inbound_messages.insert([3; 32], third);
            for id in [[1; 32], [2; 32]] {
                block.sccp_release_at.remove(hex::encode(id));
            }
            if corrupt != Some("missing") {
                block.sccp_risk.insert(
                    key,
                    SccpRiskV1 {
                        release_day: day,
                        released_today: today - u128::from(corrupt == Some("today")),
                        released_previous: previous + u128::from(corrupt == Some("previous")),
                        ..old
                    },
                );
            }
            block.commit();
            assert_eq!(
                check(&mut world, day).is_ok(),
                corrupt.is_none(),
                "{day} {corrupt:?}"
            );
        }
    }
    let mut world = world_with(|block| {
        block.sccp_risk.insert(key, old);
    });
    world.block().commit();
    check(&mut world, 4).expect("no release, so both historical buckets remain");
    let mut block = world.block();
    block.sccp_risk.insert(key, SccpRiskV1::default());
    block.commit();
    assert!(
        check(&mut world, 4).is_err(),
        "idle clock movement cannot erase a committed release"
    );
}

#[test]
fn restore_requires_the_reconciled_payout_and_exact_settled_face_even_for_zero() {
    use iroha_data_model::sccp::{
        inbound::{SccpInboundSettledV1, SccpInboundStatusV1 as Status},
        reconciliation::{SccpReconciliationRatioV1, SccpReconciliationStateV1},
        risk::{SccpRiskV1, risk_key},
    };
    let network = SccpNetworkV1::EthereumMainnet;
    let key = (network, 1);
    for (face, paid, settled, stranded, valid) in [
        (3, 1, 3, false, true),
        (3, 2, 3, false, false),
        (3, 1, 2, false, false),
        (1, 0, 1, false, true),
        (1, 0, 0, false, false),
        (1, 0, 1, true, false),
    ] {
        let id = [3; 32];
        let mut claim = held_burn(network, face);
        let mut world = world_with(|block| {
            block.sccp_inbound_messages.insert(id, claim.clone());
            block.sccp_release_at.insert(hex::encode(id), 10);
        });
        let mut block = world.block();
        let value = SccpInboundSettledV1 {
            height: 2,
            payout: paid,
        };
        claim.status = if stranded {
            Status::Stranded(value)
        } else {
            Status::Released(value)
        };
        block.sccp_inbound_messages.insert(id, claim);
        block.sccp_release_at.remove(hex::encode(id));
        block.sccp_risk.insert(
            risk_key(network, 1),
            SccpRiskV1 {
                released_today: paid,
                ..Default::default()
            },
        );
        block
            .sccp_reconciliations
            .try_insert_admitted(
                key,
                SccpReconciliationStateV1 {
                    opened_at_ms: 1,
                    closes_at_ms: 2,
                    forged_supply: 0,
                    rho: Some(SccpReconciliationRatioV1 {
                        backing: 5,
                        denominator: 10,
                    }),
                    settled_face: settled,
                },
            )
            .unwrap();
        block.commit();
        assert_eq!(
            replay_releases(&mut world, 10).is_ok(),
            valid,
            "{face} {paid} {settled} {stranded}"
        );
    }
}

#[test]
fn restore_counts_only_early_payments_against_the_remaining_grace_allowance() {
    use crate::smartcontracts::isi::sccp::test_support::sample_route;
    use iroha_data_model::sccp::{
        inbound::{SccpInboundSettledV1, SccpInboundStatusV1},
        risk::{SccpRiskV1, risk_key},
    };
    let network = SccpNetworkV1::EthereumMainnet;
    let key = risk_key(network, 1);
    // Three units already spent. A same-block proof needs two more. At most
    // five can therefore be paid before unlock even if the unlocked burn is last.
    for (early, valid) in [(5, true), (6, false)] {
        let mut world = world_with(|block| {
            let mut route = sample_route(network);
            route.revisions.get_mut(&1).unwrap().max_wrapped_supply = 100;
            block.sccp_routes.insert(network, route);
            block.sccp_risk.insert(
                key,
                SccpRiskV1 {
                    released_today: 3,
                    ..Default::default()
                },
            );
            for (id, face, unlock) in [([1; 32], 50, 10), ([2; 32], early, 11)] {
                block
                    .sccp_inbound_messages
                    .insert(id, held_burn(network, face));
                block.sccp_release_at.insert(hex::encode(id), unlock);
            }
        });
        let mut block = world.block();
        for (id, face) in [([1; 32], 50), ([2; 32], early), ([3; 32], 2)] {
            let mut claim = held_burn(network, face);
            claim.status = SccpInboundStatusV1::Released(SccpInboundSettledV1 {
                height: 2,
                payout: face,
            });
            block.sccp_inbound_messages.insert(id, claim);
            block.sccp_release_at.remove(hex::encode(id));
        }
        block.sccp_risk.insert(
            key,
            SccpRiskV1 {
                released_today: 3 + 50 + early + 2,
                ..Default::default()
            },
        );
        block.commit();
        assert_eq!(replay_releases(&mut world, 10).is_ok(), valid, "{early}");
    }
}

#[test]
fn restore_rejects_unbacked_or_retired_obligations_in_either_image() {
    use crate::smartcontracts::isi::sccp::test_support::sample_route;
    use iroha_data_model::sccp::registry::SccpRouteActivationV1;
    let network = SccpNetworkV1::EthereumMainnet;
    for bad in ["missing", "retired", "liability", "cap", "revision"] {
        let mut world = world_with(|block| {
            let mut route = sample_route(network);
            let r = route.revisions.get_mut(&1).unwrap();
            r.activation = SccpRouteActivationV1::Retired;
            r.ever_activated = true;
            match bad {
                "missing" | "retired" => {
                    block.sccp_pending_counts.insert((network, 1), (0, 1));
                }
                "liability" => r.liability = 1,
                "cap" => {
                    r.activation = SccpRouteActivationV1::InboundOnly;
                    r.liability = r.max_wrapped_supply + 1;
                }
                _ => r.revision = 2,
            }
            if bad != "missing" {
                block.sccp_routes.insert(network, route);
            }
        });
        let check = |world: &mut WorldData| {
            validate_revision_obligations(
                &mut world.sccp_routes,
                &mut world.sccp_pending_counts,
                None,
            )
        };
        assert!(check(&mut world).is_err(), "current {bad}");
        let mut block = world.block();
        let mut route = sample_route(network);
        let retired = route.revisions.get_mut(&1).unwrap();
        retired.activation = SccpRouteActivationV1::Retired;
        retired.ever_activated = true;
        block.sccp_routes.insert(network, route);
        block.sccp_pending_counts.remove((network, 1));
        block.commit();
        assert!(check(&mut world).is_err(), "predecessor {bad}");
        world.block().commit();
        check(&mut world).expect("drained and retired");
    }
}

#[test]
fn sccp_destinations_restore_dense_permanent_reservations_even_after_removal() {
    use crate::smartcontracts::isi::sccp::test_support::sample_route;
    let network = SccpNetworkV1::EthereumMainnet;
    let registered = sample_route(network);
    let mut removed = registered.clone();
    let first = removed.revisions.remove(&1).unwrap().destination_word;
    let mut other = first;
    other[31] ^= 1;
    for case in [
        "removed",
        "next removed",
        "unreserved",
        "deleted",
        "reassigned",
        "duplicate",
        "gap",
        "parent gap",
        "resurrected",
        "wrong deployment",
    ] {
        let mut world = World::default();
        let mut parent = world.block();
        parent.sccp_routes.insert(network, removed.clone());
        if case == "parent gap" {
            parent.sccp_destination_words.insert(other, (network, 2));
        } else if !matches!(case, "unreserved" | "wrong deployment") {
            parent.sccp_destination_words.insert(first, (network, 1));
        }
        parent.commit();
        let mut block = world.block();
        match case {
            "removed" => {}
            "next removed" => {
                block.sccp_destination_words.insert(other, (network, 2));
            }
            "deleted" => {
                block.sccp_destination_words.remove(first);
            }
            "reassigned" => {
                block.sccp_destination_words.insert(first, (network, 2));
                block.sccp_destination_words.insert(other, (network, 1));
            }
            "duplicate" => {
                block.sccp_destination_words.insert(other, (network, 1));
            }
            "gap" => {
                block
                    .sccp_destination_words
                    .insert(other, (network, u32::MAX));
            }
            "parent gap" => {
                block.sccp_destination_words.insert(first, (network, 1));
            }
            "unreserved" | "resurrected" | "wrong deployment" => {
                block.sccp_routes.insert(network, registered.clone());
                if case == "wrong deployment" {
                    block.sccp_destination_words.insert(other, (network, 1));
                }
            }
            _ => unreachable!(),
        }
        block.commit();
        let mut restored = World::default();
        let original = encoded(&restored);
        let image = encoded(&world);
        let result = restore(&image, &mut restored);
        if matches!(case, "removed" | "next removed") {
            result.unwrap();
            assert_eq!(encoded(&restored), image);
            let state: &mut WorldData = &mut world;
            let budget = AllocationBudget::new(4096);
            let held = budget.try_reserve_bytes(4096).unwrap();
            let error = destinations::validate(
                &mut state.sccp_routes,
                &mut state.sccp_destination_words,
                &mut state.sccp_control_messages,
                &DEFAULT_TEST_NETWORK_ID,
                &budget,
            )
            .unwrap_err();
            assert!(matches!(
                error,
                SccpRestoreError::Admission(AllocationRefusal::Capacity {
                    reserved_bytes: 4096,
                    limit_bytes: 4096,
                    release,
                    ..
                }) if budget.is_source_of(&release)
            ));
            drop(held);
            destinations::validate(
                &mut state.sccp_routes,
                &mut state.sccp_destination_words,
                &mut state.sccp_control_messages,
                &DEFAULT_TEST_NETWORK_ID,
                &budget,
            )
            .unwrap();
            assert_eq!(budget.reserved_bytes(), 0);
        } else {
            let error = result.expect_err(case);
            assert!(
                error.to_string().contains("sccp_destination_words"),
                "{case}: {error}"
            );
            assert_eq!(encoded(&restored), original);
        }
    }
}

#[test]
fn sccp_snapshot_preserves_permanent_obligations_across_undo() {
    use crate::smartcontracts::isi::sccp::test_support::sample_route;
    use iroha_data_model::sccp::{native::SccpQuarantineV1, registry::SccpRouteActivationV1};
    let network = SccpNetworkV1::EthereumMainnet;
    let quarantine = SccpQuarantineV1 {
        certificate_id: [0x51; 32],
        since_height: 3,
    };
    for change in [
        "same",
        "quarantine",
        "remove staged",
        "remove held",
        "remove live",
        "drop quarantine",
        "rewrite quarantine",
        "activation history",
        "drain",
        "frozen pause",
        "unwind drain",
        "frozen live",
        "two live",
        "revive retired",
    ] {
        let world = World::default();
        let mut route = sample_route(network);
        let prior = route.revisions.get_mut(&1).unwrap();
        match change {
            "remove held" | "drop quarantine" | "rewrite quarantine" => {
                prior.quarantine = Some(quarantine)
            }
            "remove live" | "activation history" | "drain" | "frozen live" | "two live" => {
                prior.activation = SccpRouteActivationV1::Bidirectional;
                prior.ever_activated = true;
            }
            "frozen pause" => {
                prior.activation = SccpRouteActivationV1::Paused;
                prior.ever_activated = true;
            }
            "unwind drain" => {
                prior.activation = SccpRouteActivationV1::InboundOnly;
                prior.ever_activated = true;
            }
            "revive retired" => {
                prior.activation = SccpRouteActivationV1::Retired;
                prior.ever_activated = true;
            }
            _ => {}
        }
        let mut parent = world.block();
        parent
            .sccp_destination_words
            .insert(route.revisions[&1].destination_word, (network, 1));
        parent.sccp_routes.insert(network, route.clone());
        parent.commit();
        let next = route.revisions.get_mut(&1).unwrap();
        match change {
            "same" => {}
            "quarantine" => next.quarantine = Some(quarantine),
            "remove staged" | "remove held" | "remove live" => {
                route.revisions.remove(&1);
            }
            "drop quarantine" => next.quarantine = None,
            "rewrite quarantine" => next.quarantine.as_mut().unwrap().certificate_id[0] ^= 1,
            "activation history" => next.ever_activated = false,
            "drain" => next.activation = SccpRouteActivationV1::InboundOnly,
            "unwind drain" => next.activation = SccpRouteActivationV1::Paused,
            "frozen live" | "frozen pause" => next.destination_frozen = true,
            "two live" => {
                let mut second = *next;
                second.revision = 2;
                second.activation = SccpRouteActivationV1::Paused;
                route.revisions.insert(2, second);
            }
            "revive retired" => next.activation = SccpRouteActivationV1::InboundOnly,
            _ => unreachable!(),
        }
        let mut block = world.block();
        block.sccp_routes.insert(network, route);
        block.commit();
        let mut restored = World::default();
        let original = encoded(&restored);
        let image = encoded(&world);
        let result = restore(&image, &mut restored);
        if matches!(
            change,
            "same" | "quarantine" | "remove staged" | "drain" | "frozen pause"
        ) {
            result.unwrap();
            assert_eq!(encoded(&restored), image, "{change}");
        } else {
            assert!(
                result.unwrap_err().to_string().contains("sccp_routes"),
                "{change}"
            );
            assert_eq!(encoded(&restored), original, "{change}");
        }
    }
}

#[test]
fn sccp_review_restore_joins_both_images_and_never_rolls_back_a_floor() {
    use crate::smartcontracts::isi::sccp::test_support::{
        sample_generation_at, sample_pin, sample_route,
    };
    use iroha_data_model::sccp::risk::{SccpRiskV1, risk_key};
    let network = SccpNetworkV1::EthereumMainnet;
    let key = risk_key(network, 1);
    let pin = sample_pin(&sample_generation_at(2, 42));
    let proof = SccpRiskV1 {
        rotation_client_revision: 1,
        proven_rotation: Some(pin),
        ..Default::default()
    };
    let check = |world: &mut WorldData| {
        validate_revision_obligations(
            &mut world.sccp_routes,
            &mut world.sccp_pending_counts,
            Some(&mut world.sccp_risk),
        )
    };
    let route = |floor, frozen| {
        let mut route = sample_route(network);
        let revision = route.revisions.get_mut(&1).unwrap();
        revision.forgery_floor = floor;
        revision.destination_frozen = frozen;
        route
    };
    for (floor, frozen, evidence) in [
        (0, false, None),
        (2, false, None),
        (3, false, Some(proof)),
        (u64::MAX, true, Some(proof)),
        (
            u64::MAX,
            false,
            Some(SccpRiskV1 {
                frozen_void_client_revision: 2,
                ..proof
            }),
        ),
    ] {
        let mut world = world_with(|block| {
            block.sccp_routes.insert(network, route(floor, frozen));
            if let Some(row) = evidence {
                block.sccp_risk.insert(key, row);
            }
        });
        assert!(
            check(&mut world).is_err(),
            "unsupported current floor {floor}"
        );
        let mut block = world.block();
        block.sccp_routes.insert(network, route(u64::MAX, true));
        block.sccp_risk.insert(
            key,
            SccpRiskV1 {
                frozen_void_client_revision: 2,
                ..proof
            },
        );
        block.commit();
        assert!(
            check(&mut world).is_err(),
            "unsupported predecessor floor {floor}"
        );
        world.block().commit();
        check(&mut world).expect("backed frozen review");
    }

    for change in [
        "lower",
        "deployment",
        "initial",
        "thaw",
        "cap",
        "word",
        "registration",
        "escrow",
    ] {
        let mut world = world_with(|block| {
            block
                .sccp_routes
                .insert(network, route(2, change == "thaw"));
            block.sccp_risk.insert(key, proof);
        });
        check(&mut world).expect("historically backed review");
        let mut next = route(2, false);
        let revision = next.revisions.get_mut(&1).unwrap();
        match change {
            "lower" => revision.forgery_floor = 1,
            "deployment" => {
                let iroha_data_model::sccp::deployment::SccpDeploymentV1::Evm(ref mut deployment) =
                    revision.deployment
                else {
                    unreachable!()
                };
                deployment.address[0] ^= 1;
            }
            "initial" => revision.initial_committee.until_ms += 1,
            "cap" => revision.max_wrapped_supply += 1,
            "word" => revision.destination_word[31] ^= 1,
            "registration" => revision.registered_at_height += 1,
            "escrow" => next.escrow = crate::smartcontracts::isi::sccp::test_support::authority(7),
            _ => {}
        }
        let mut block = world.block();
        block.sccp_routes.insert(network, next);
        block.commit();
        assert!(check(&mut world).is_err(), "changed {change}");
    }
}

#[test]
fn minimum_reserve_preserves_rounded_claims_and_full_width_products() {
    use iroha_data_model::sccp::reconciliation::SccpReconciliationRatioV1 as Rate;

    for denominator in 1..=12_u128 {
        for backing in 0..=denominator {
            let rate = Rate {
                backing,
                denominator,
            };
            for pending in 0..=denominator {
                let minimum = minimum_reserve(rate, pending).unwrap();
                assert_eq!(minimum, (pending * backing).div_ceil(denominator));
                // Splitting earlier claims can increase the residual, never reduce it.
                for first in 0..=denominator - pending {
                    let second = denominator - pending - first;
                    let left =
                        backing - first * backing / denominator - second * backing / denominator;
                    assert!(left >= minimum);
                }
            }
            assert_eq!(minimum_reserve(rate, denominator + 1), None);
        }
    }
    let full = Rate {
        backing: u128::MAX - 1,
        denominator: u128::MAX,
    };
    assert_eq!(minimum_reserve(full, 1), Some(1));
    assert_eq!(minimum_reserve(full, u128::MAX - 1), Some(u128::MAX - 1));
    assert_eq!(
        minimum_reserve(
            Rate {
                backing: 0,
                denominator: 0
            },
            0
        ),
        None
    );
}

#[test]
fn risk_snapshot_binds_closed_face_to_original_cutoff_and_undo() {
    use iroha_data_model::sccp::{
        light_client::SccpLcPointV1,
        params::SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1,
        reconciliation::{SccpReconciliationRatioV1, SccpReconciliationStateV1},
        risk::{SccpProofWindowV1, SccpRiskV1, risk_key},
    };
    let mut world = World::default();
    let key = (SccpNetworkV1::EthereumMainnet, 1);
    let row_key = risk_key(key.0, key.1);
    let window = SccpProofWindowV1 {
        source: SccpLcPointV1 {
            source_height: 3,
            block_hash: [4; 32],
            source_time_ms: 1 + SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1,
        },
        light_client_revision: 1,
        start_lc: 10,
        window_ms: SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1,
        refund_shortfall: None,
    };
    let row = SccpRiskV1 {
        latest_verified_height: 3,
        pending_inbound_amount: 7,
        proof_window: Some(window),
        ..SccpRiskV1::default()
    };
    let mut block = world.block();
    let mut route = crate::smartcontracts::isi::sccp::test_support::sample_route(key.0);
    // Ten units priced at 5/10, three already settled for one, seven still pending.
    route.revisions.get_mut(&1).unwrap().liability = 4;
    block.sccp_routes.insert(key.0, route);
    block.sccp_risk.insert(row_key, row);
    block
        .sccp_reconciliations
        .try_insert_admitted(
            key,
            SccpReconciliationStateV1 {
                opened_at_ms: 1,
                closes_at_ms: window.source.source_time_ms + window.window_ms,
                forged_supply: 0,
                rho: Some(SccpReconciliationRatioV1 {
                    backing: 5,
                    denominator: 10,
                }),
                settled_face: 3,
            },
        )
        .unwrap();
    block.commit();
    let validate = |world: &mut WorldData| {
        validate_risk_windows(
            &mut world.sccp_reconciliations,
            &mut world.sccp_risk,
            &mut world.sccp_routes,
            &mut world.sccp_pending_refund_amount,
        )
    };
    validate(&mut world).unwrap();
    // Both cuts need the entire grace period, even at the last millisecond.
    let mut block = world.block();
    block
        .sccp_governance_revisions
        .insert(SccpGovernanceSubjectV1::LightClient(key.0), 1);
    let deadline = window.start_lc + window.window_ms;
    *block.sccp_liability_clock.get_mut() = deadline - 1;
    block.commit();
    world.block().commit();
    let check_grace = |world: &mut WorldData| {
        validate_risk_deployments(
            &mut world.sccp_risk,
            &mut world.sccp_routes,
            &mut world.sccp_governance_revisions,
            &mut world.sccp_reconciliations,
            &world.sccp_liability_clock,
            &mut world.sccp_committee_generations,
            &world.sccp_committee_current,
        )
    };
    assert!(
        check_grace(&mut world).is_err(),
        "priced one millisecond early"
    );
    let mut block = world.block();
    *block.sccp_liability_clock.get_mut() = deadline;
    block.commit();
    assert!(check_grace(&mut world).is_err(), "underage predecessor");
    world.block().commit();
    check_grace(&mut world).expect("inclusive grace boundary");
    for corrupt in [
        // Each of these two cuts is well-formed in isolation. Neither may
        // replace the already priced source or restart its grace period.
        SccpRiskV1 {
            proof_window: Some(SccpProofWindowV1 {
                source: SccpLcPointV1 {
                    block_hash: [5; 32],
                    ..window.source
                },
                ..window
            }),
            ..row
        },
        SccpRiskV1 {
            proof_window: Some(SccpProofWindowV1 {
                start_lc: window.start_lc + 1,
                ..window
            }),
            ..row
        },
        SccpRiskV1 {
            pending_inbound_amount: 6,
            ..row
        },
        SccpRiskV1 {
            latest_verified_height: 4,
            ..row
        },
        SccpRiskV1 {
            proof_window: None,
            ..row
        },
    ] {
        let mut block = world.block();
        block.sccp_risk.insert(row_key, corrupt);
        block.commit();
        assert!(validate(&mut world).is_err(), "bad current proof window");
        let mut block = world.block();
        block.sccp_risk.insert(row_key, row);
        block.commit();
        assert!(validate(&mut world).is_err(), "bad undo proof window");
        world.block().commit();
        validate(&mut world).unwrap();
    }
    // A valid current reserve cannot excuse a shortfall in the undo image.
    let mut block = world.block();
    let mut route = block.sccp_routes.get(&key.0).unwrap().clone();
    route.revisions.get_mut(&1).unwrap().liability = 3;
    block.sccp_routes.insert(key.0, route.clone());
    block.commit();
    assert!(validate(&mut world).is_err(), "3 < ceil(7 * 5 / 10)");
    let mut block = world.block();
    route.revisions.get_mut(&1).unwrap().liability = 5;
    block.sccp_routes.insert(key.0, route.clone());
    block.commit();
    assert!(validate(&mut world).is_err(), "underfunded predecessor");
    world.block().commit();
    validate(&mut world).expect("several individual floors may leave additional dust");
    let mut block = world.block();
    route.revisions.get_mut(&1).unwrap().liability = 6;
    block.sccp_routes.insert(key.0, route.clone());
    block.commit();
    assert!(
        validate(&mut world).is_err(),
        "a haircut cannot leave more than the original five"
    );
    let mut block = world.block();
    block
        .sccp_pending_refund_amount
        .try_insert_admitted(key, 1)
        .unwrap();
    block.commit();
    assert!(
        validate(&mut world).is_err(),
        "current refund cannot explain predecessor surplus"
    );
    world.block().commit();
    validate(&mut world).expect("the additional unit belongs to a priority refund");
    let mut block = world.block();
    route.revisions.get_mut(&1).unwrap().liability = 5;
    block.sccp_routes.insert(key.0, route);
    block
        .sccp_pending_refund_amount
        .try_insert_admitted(key, 2)
        .unwrap();
    block.commit();
    assert!(
        validate(&mut world).is_err(),
        "priority refunds consume their own reserve"
    );
}

#[test]
fn snapshot_checks_refund_haircut_and_last_discharge() {
    use iroha_data_model::sccp::{
        light_client::SccpLcPointV1,
        params::SCCP_MIN_FORGERY_EVIDENCE_GRACE_MS_V1 as GRACE,
        reconciliation::{SccpReconciliationRatioV1 as Rate, SccpReconciliationStateV1},
        risk::{SccpProofWindowV1, SccpRiskV1, risk_key},
    };
    let key = (SccpNetworkV1::EthereumMainnet, 1);
    for (remaining, liability, valid) in [
        (10, 5, true),
        (11, 5, false),
        (7, 3, false),
        (7, 4, true),
        (7, 5, true),
        (7, 6, false),
        (0, 1, false),
        (0, 0, true),
    ] {
        let mut world = world_with(|block| {
            let mut route = crate::smartcontracts::isi::sccp::test_support::sample_route(key.0);
            route.revisions.get_mut(&1).unwrap().liability = liability;
            block.sccp_routes.insert(key.0, route);
            if remaining != 0 {
                block
                    .sccp_pending_refund_amount
                    .try_insert_admitted(key, remaining)
                    .unwrap();
            }
            block
                .sccp_reconciliations
                .try_insert_admitted(
                    key,
                    SccpReconciliationStateV1 {
                        opened_at_ms: 1,
                        closes_at_ms: 1 + 2 * GRACE,
                        forged_supply: 0,
                        rho: Some(Rate {
                            backing: 0,
                            denominator: 1,
                        }),
                        settled_face: 0,
                    },
                )
                .unwrap();
            block.sccp_risk.insert(
                risk_key(key.0, key.1),
                SccpRiskV1 {
                    proof_window: Some(SccpProofWindowV1 {
                        source: SccpLcPointV1 {
                            source_height: 3,
                            block_hash: [4; 32],
                            source_time_ms: 1 + GRACE,
                        },
                        light_client_revision: 1,
                        start_lc: 10,
                        window_ms: GRACE,
                        refund_shortfall: Some(Rate {
                            backing: 5,
                            denominator: 10,
                        }),
                    }),
                    ..SccpRiskV1::default()
                },
            );
        });
        let state: &mut WorldData = &mut world;
        assert_eq!(
            validate_risk_windows(
                &mut state.sccp_reconciliations,
                &mut state.sccp_risk,
                &mut state.sccp_routes,
                &mut state.sccp_pending_refund_amount
            )
            .is_ok(),
            valid,
            "remaining {remaining}, liability {liability}"
        );
    }
}

#[test]
fn snapshot_rejects_pending_count_drift_even_with_exact_amounts() {
    let key = (SccpNetworkV1::EthereumMainnet, 1);
    let extra = (SccpNetworkV1::EthereumMainnet, 2);
    for counts in [None, Some((1, 1)), Some((2, 0)), Some((2, 2)), Some((2, 1))] {
        let mut world = sccp_world();
        let mut block = world.block();
        block
            .sccp_pending_refund_amount
            .try_insert_admitted(key, 7)
            .unwrap();
        block
            .sccp_outbound_messages
            .insert([3; 32], refund_record(7, true));
        block
            .sccp_outbound_messages
            .insert([4; 32], refund_record(7, false));
        if let Some(counts) = counts {
            block.sccp_pending_counts.insert(key, counts);
            if counts == (2, 1) {
                // A row without a pending message must be absent, even on the same route.
                block.sccp_pending_counts.insert(extra, (1, 0));
            }
        } else {
            block.sccp_pending_counts.remove(key);
        }
        block.commit();

        let mut restored = World::default();
        let initial = encoded(&restored);
        for cut in ["current", "predecessor"] {
            let error = restore(&encoded(&world), &mut restored).expect_err(cut);
            assert!(
                error.to_string().contains("sccp_pending_counts"),
                "{cut}: {error}"
            );
            assert_eq!(
                encoded(&restored),
                initial,
                "no publication on {cut} mismatch"
            );
            let mut block = world.block();
            block.sccp_pending_counts.insert(key, (2, 1));
            block.sccp_pending_counts.remove(extra);
            block.commit();
        }
        let valid = encoded(&world);
        restore(&valid, &mut restored).expect("both cuts agree");
        assert_eq!(encoded(&restored), valid);

        // A local refusal remains retryable even for otherwise valid rows.
        let state: &mut WorldData = &mut world;
        let error = validate_pending_settlements(
            &mut state.sccp_inbound_messages,
            &mut state.sccp_outbound_messages,
            &mut state.sccp_pending_counts,
            &mut state.sccp_pending_refund_amount,
            &AllocationBudget::new(0),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            SccpRestoreError::Storage(mv::storage::AdmittedStorageError::Allocation(_))
        ));
    }
}

#[test]
fn reconciliation_snapshot_refuses_inexact_refund_counters_in_either_cut() {
    let key = (SccpNetworkV1::EthereumMainnet, 1);
    for corrupt_undo in [false, true] {
        let world = World::default();
        {
            let mut block = world.block();
            block
                .sccp_outbound_messages
                .insert([1; 32], refund_record(2, true));
            block
                .sccp_outbound_messages
                .insert([2; 32], refund_record(3, true));
            block.sccp_pending_counts.insert(key, (0, 2));
            block.sccp_routes.insert(
                key.0,
                crate::smartcontracts::isi::sccp::test_support::sample_route(key.0),
            );
            block
                .sccp_pending_refund_amount
                .try_insert_admitted(key, 4)
                .unwrap();
            block.commit();
        }
        if corrupt_undo {
            // The current cut is repaired, while the exact predecessor still understates it.
            let mut block = world.block();
            block
                .sccp_pending_refund_amount
                .try_insert_admitted(key, 5)
                .unwrap();
            block.commit();
        }
        let mut restored = World::default();
        let before = encoded(&restored);
        let error = restore(&encoded(&world), &mut restored)
            .expect_err("refund reserve must match both cuts");
        assert!(
            error.to_string().contains("sccp_pending_refund_amount"),
            "{error}"
        );
        assert_eq!(
            encoded(&restored),
            before,
            "failed restoration must not publish any field"
        );
    }
}

#[test]
fn reconciliation_snapshot_refuses_refund_sum_overflow() {
    let world = World::default();
    let mut block = world.block();
    block
        .sccp_outbound_messages
        .insert([1; 32], refund_record(u128::MAX, true));
    block
        .sccp_outbound_messages
        .insert([2; 32], refund_record(1, true));
    block
        .sccp_pending_refund_amount
        .try_insert_admitted((SccpNetworkV1::EthereumMainnet, 1), u128::MAX)
        .unwrap();
    block.commit();
    let mut restored = World::default();
    let error = restore(&encoded(&world), &mut restored)
        .expect_err("overflow cannot produce a refund reserve");
    assert!(
        error.to_string().contains("sccp_pending_refund_amount"),
        "{error}"
    );
}

#[test]
fn reconciliation_snapshot_requires_quarantine_and_open_supply_bound_in_both_cuts() {
    use iroha_data_model::sccp::{
        native::SccpQuarantineV1, reconciliation::SccpReconciliationStateV1,
    };
    let key = (SccpNetworkV1::EthereumMainnet, 1);
    for (corrupt_undo, missing, overflowing) in [
        (false, true, false),
        (false, false, false),
        (true, false, false),
        (false, false, true),
        (true, false, true),
    ] {
        let world = World::default();
        let route = |valid| {
            let mut route = crate::smartcontracts::isi::sccp::test_support::sample_route(key.0);
            let revision = route.revisions.get_mut(&key.1).unwrap();
            revision.quarantine = (valid || overflowing).then_some(SccpQuarantineV1 {
                certificate_id: [8; 32],
                since_height: 1,
            });
            revision.liability = if overflowing && !valid { u128::MAX } else { 8 };
            route
        };
        {
            let mut block = world.block();
            block
                .sccp_reconciliations
                .try_insert_admitted(
                    key,
                    SccpReconciliationStateV1 {
                        opened_at_ms: 1,
                        closes_at_ms: 10,
                        forged_supply: 7,
                        rho: None,
                        settled_face: 0,
                    },
                )
                .unwrap();
            block
                .sccp_reconciliation_proven
                .try_insert_admitted((key.0, key.1, [1; 32]), 7)
                .unwrap();
            if !missing {
                block.sccp_routes.insert(key.0, route(false));
            }
            block.commit();
        }
        if corrupt_undo {
            let mut block = world.block();
            block.sccp_routes.insert(key.0, route(true));
            block.commit();
        }
        let mut restored = World::default();
        let before = encoded(&restored);
        let error = restore(&encoded(&world), &mut restored)
            .expect_err("reconciliation must keep its exact quarantined source in both cuts");
        assert!(
            error.to_string().contains("sccp_reconciliations"),
            "{error}"
        );
        assert_eq!(encoded(&restored), before);
    }
}

#[test]
fn reconciliation_snapshot_preserves_original_current_undo_and_rebuilds_due_order() {
    use crate::smartcontracts::isi::sccp::reconciliation_store as records;
    use iroha_data_model::sccp::reconciliation::{
        SccpReconciliationRatioV1, SccpReconciliationStateV1,
    };
    let world = World::default();
    let key = (SccpNetworkV1::EthereumMainnet, 1);
    let first = SccpReconciliationStateV1 {
        opened_at_ms: 1,
        closes_at_ms: 10,
        forged_supply: 7,
        rho: None,
        settled_face: 0,
    };
    {
        let mut block = world.block();
        let mut route = crate::smartcontracts::isi::sccp::test_support::sample_route(key.0);
        let revision = route.revisions.get_mut(&key.1).unwrap();
        revision.quarantine = Some(iroha_data_model::sccp::native::SccpQuarantineV1 {
            certificate_id: [8; 32],
            since_height: 1,
        });
        revision.liability = 8;
        block
            .sccp_destination_words
            .insert(revision.destination_word, key);
        block.sccp_routes.insert(key.0, route);
        block
            .sccp_reconciliations
            .try_insert_admitted(key, first)
            .unwrap();
        block
            .sccp_reconciliation_proven
            .try_insert_admitted((key.0, key.1, [1; 32]), 7)
            .unwrap();
        block
            .sccp_pending_refund_amount
            .try_insert_admitted(key, 5)
            .unwrap();
        block
            .sccp_outbound_messages
            .insert([2; 32], refund_record(5, true));
        block.sccp_pending_counts.insert(key, (0, 1));
        block.commit();
    }
    {
        let mut block = world.block();
        let mut route = block.sccp_routes.get(&key.0).unwrap().clone();
        route.revisions.get_mut(&key.1).unwrap().liability = 0;
        block.sccp_routes.insert(key.0, route);
        block
            .sccp_reconciliations
            .try_insert_admitted(
                key,
                SccpReconciliationStateV1 {
                    rho: Some(SccpReconciliationRatioV1 {
                        backing: 3,
                        denominator: 10,
                    }),
                    ..first
                },
            )
            .unwrap();
        block
            .sccp_pending_refund_amount
            .try_remove_admitted(key)
            .unwrap();
        block.sccp_pending_counts.remove(key);
        block
            .sccp_outbound_messages
            .insert([2; 32], refund_record(5, false));
        block.commit();
    }
    let expected = encoded(&world);
    let mut restored = World::default();
    restore(&expected, &mut restored).unwrap();
    assert_eq!(encoded(&restored), expected);
    assert!(records::proven(&restored.view(), key, &[1; 32]));
    assert_eq!(records::earliest_due(&restored.view(), u64::MAX), None);
    let replacement = restored.block_and_revert();
    assert_eq!(records::get(&replacement, &key), Some(&first));
    assert_eq!(records::pending_refunds(&replacement, &key), 5);
    assert_eq!(
        records::earliest_due(&replacement, 10),
        Some((10, key.0, key.1))
    );
}

#[test]
fn frozen_recovery_restores_both_cuts_and_rejects_skipped_unvetted_rows() {
    use crate::smartcontracts::isi::sccp::light_client_set::RetainedSccpLcSet;
    use iroha_data_model::sccp::light_client::{
        SccpLcCheckpointDataV1, SccpLcCheckpointOriginV1, SccpLcFreezeReasonV1, SccpLcHeadV1,
        SccpLcParliamentFreezeV1, SccpLcPointV1, SccpLightClientParamsV1,
    };
    use iroha_sccp::light_client::state::{SccpLcConsensusSetRefV1, state_hash};

    let network = SccpNetworkV1::EthereumMainnet;
    let marker = store::recovery_key(network);
    let cursor = store::prune_cursor_key(network, true);
    let params = SccpLightClientParamsV1::defaults_for(network).unwrap();
    let head = SccpLcHeadV1 {
        latest_set_id: 1,
        latest_finalized: SccpLcPointV1 {
            source_height: 100,
            block_hash: [2; 32],
            source_time_ms: 1_000,
        },
        last_progress_taira_ms: 8_000,
    };
    let frozen = Some(SccpLcFreezeReasonV1::Parliament(SccpLcParliamentFreezeV1 {
        proposal_id: [1; 32],
    }));
    let client = SccpLightClientV1 {
        params,
        head,
        frozen,
        state_hash: state_hash(&params, &head, frozen.as_ref()),
    };
    let pin = SccpLcCheckpointV1 {
        data: SccpLcCheckpointDataV1 {
            source_height: 100,
            block_hash: [2; 32],
            state_root: None,
            receipts_or_tx_root: [3; 32],
            source_time_ms: 1_000,
        },
        recorded_at_taira_ms: 8_000,
        origin: SccpLcCheckpointOriginV1::Parliament,
    };
    let profiles = iroha_sccp::light_client::profile::SccpChainProfilesV1::genesis();
    let deadline = profiles
        .ethereum
        .period_end_ms(head.latest_set_id)
        .unwrap()
        .saturating_add(params.ws_bound_ms)
        .min(profiles.supported_until_ms(network).unwrap());
    for malformed in [None, Some(0), Some(1), Some(2), Some(3)] {
        let world = World::default();
        let mut block = world.block();
        block.sccp_light_clients.insert(network, client);
        let set = RetainedSccpLcSet::admit(
            SccpLcConsensusSetRefV1 {
                set_id: 1,
                valid_from_source_height: 100,
                superseded_at_source_ms: None,
                set_bytes: &[1],
            },
            block.sccp_light_client_sets.allocation_budget(),
        )
        .unwrap();
        block
            .sccp_light_client_sets
            .try_insert_admitted((network, 1), set)
            .unwrap();
        block
            .sccp_light_client_checkpoints
            .insert((network, 100), pin);
        block.sccp_light_client_checkpoints.insert(
            (network, 150),
            SccpLcCheckpointV1 {
                data: SccpLcCheckpointDataV1 {
                    source_height: 150,
                    ..pin.data
                },
                origin: SccpLcCheckpointOriginV1::Advance,
                ..pin
            },
        );
        block.sccp_light_client_stride_index.insert(
            marker,
            if malformed == Some(2) {
                deadline + 1
            } else {
                deadline
            },
        );
        block
            .sccp_light_client_stride_index
            .insert((network, 0), 100);
        if malformed == Some(0) {
            // A forged predecessor cursor would hide the non-Parliament row at 150.
            block.sccp_light_client_stride_index.insert(cursor, 100);
        }
        block.commit();
        let mut block = world.block();
        block.sccp_light_client_stride_index.insert(
            marker,
            if malformed == Some(3) {
                deadline - 1
            } else {
                deadline
            },
        );
        if malformed != Some(1) {
            block.sccp_light_client_checkpoints.remove((network, 150));
        }
        block.sccp_light_client_stride_index.insert(cursor, 100);
        block.commit();
        let mut restored = World::default();
        let result = restore(&encoded(&world), &mut restored);
        if malformed.is_some() {
            assert!(result.is_err());
            assert!(store::light_clients::is_empty(&restored.view()));
            continue;
        }
        result.unwrap();
        assert_eq!(
            store::light_client_stride_index::get(&restored.view(), &cursor),
            Some(&100)
        );
        let undo = restored.block_and_revert();
        assert_eq!(store::light_client_stride_index::get(&undo, &cursor), None);
        assert_eq!(
            store::light_client_stride_index::get(&undo, &marker),
            Some(&deadline)
        );
        assert!(store::light_client_checkpoints::contains(
            &undo,
            &(network, 150)
        ));
    }
}

#[test]
fn pruning_progress_restores_current_and_predecessor_cursors_separately_from_source_strides() {
    let world = World::default();
    let network = SccpNetworkV1::EthereumMainnet;
    let key = store::prune_cursor_key(network, true);
    for height in [u64::MAX, 25] {
        let mut block = world.block();
        block.sccp_light_client_stride_index.insert(key, height);
        block
            .sccp_light_client_stride_index
            .insert((network, key.1), 0);
        block.commit();
    }
    let mut restored = World::default();
    restore(&encoded(&world), &mut restored).unwrap();
    assert_eq!(
        store::light_client_stride_index::get(&restored.view(), &key),
        Some(&25)
    );
    let undo = restored.block_and_revert();
    assert_eq!(
        store::light_client_stride_index::get(&undo, &key),
        Some(&u64::MAX)
    );
    assert_eq!(
        store::light_client_stride_index::get(&undo, &(network, key.1)),
        Some(&0)
    );
    drop(undo);
    for (key, height) in [(key, 0), ((SccpNetworkV1::SoraTaira, u64::MAX), 8)] {
        let world = World::default();
        let mut block = world.block();
        block.sccp_light_client_stride_index.insert(key, height);
        block.commit();
        assert!(restore(&encoded(&world), &mut World::default()).is_err());
    }
}

#[test]
fn sccp_snapshot_preserves_every_current_and_undo_envelope() {
    let original = sccp_world();
    let expected = encoded(&original);
    let mut restored = World::default();
    restore(&expected, &mut restored).expect("restore every SCCP envelope");
    assert_eq!(encoded(&restored), expected);
    {
        let prior = original.block_and_revert();
        let replacement = restored.block_and_revert();
        let mut left = String::new();
        let mut right = String::new();
        serialize_block_envelope(&prior, &mut left);
        serialize_block_envelope(&replacement, &mut right);
        assert_eq!(left, right, "the undo records restore identically");
        assert_eq!(*replacement.sccp_reset_nonce.get(), Some([1; 32]));
        assert_eq!(*replacement.sccp_committee_current.get(), 1);
        assert_eq!(replacement.sccp_committee_generations.len(), 1);
        assert_eq!(
            replacement.sccp_anchor_open.get().as_slice()[0].core_hash,
            [1; 32]
        );
        assert_eq!(replacement.sccp_anchor_chunks.len(), 1);
        assert_eq!(replacement.sccp_fast_pauses.len(), 1);
        assert_eq!(replacement.sccp_fast_pause_rounds.len(), 1);
        assert_eq!(replacement.sccp_fast_pause_suspended_until_ms.len(), 1);
        assert_eq!(
            replacement
                .sccp_pause_panel
                .get()
                .as_ref()
                .unwrap()
                .panel_seq,
            1
        );
        assert_eq!(replacement.sccp_block_commitments.len(), 1);
        assert_eq!(replacement.sccp_history.get().size, 1);
        let first = replacement.sccp_history_leaves.get(&0).unwrap().1;
        assert_eq!(replacement.sccp_history.get().peaks.as_slice(), &[first]);
        assert_eq!(replacement.sccp_light_client_checkpoints.len(), 1);
        assert_eq!(
            replacement.sccp_anchor_open.get().as_slice()[0].core_hash,
            [1; 32]
        );
        assert_eq!(replacement.sccp_anchor_chunks.len(), 1);
    }
    {
        let view = restored.view();
        assert_eq!(*view.sccp_reset_nonce(), Some([3; 32]));
        assert_eq!(*view.sccp_committee_current(), 2);
        assert_eq!(view.sccp_committee_generations().len(), 2);
        assert_eq!(view.sccp_anchor_open().as_slice()[0].core_hash, [2; 32]);
        assert_eq!(view.sccp_anchor_chunks().len(), 2);
        assert_eq!(view.sccp_fast_pauses().len(), 1);
        assert_eq!(view.sccp_fast_pause_rounds().len(), 1);
        assert_eq!(view.sccp_fast_pause_suspended_until_ms().len(), 1);
        assert_eq!(view.sccp_pause_panel().as_ref().unwrap().panel_seq, 2);
        assert_eq!(view.sccp_block_commitments().len(), 2);
        assert_eq!(view.sccp_history_leaves().len(), 2);
        let history = view.sccp_history();
        assert_eq!(history.size, 2);
        let leaves = [0, 1].map(|index| view.sccp_history_leaves().get(&index).unwrap().1);
        assert_eq!(
            iroha_sccp::v1::history::HistoryAccumulatorV1::root_from_parts(
                history.size,
                &history.peaks,
            )
            .unwrap(),
            iroha_sccp::v1::history::history_root(&leaves).unwrap()
        );
        assert!(view.sccp_parameters().is_some());
        assert_eq!(view.sccp_anchor_open().as_slice()[0].core_hash, [2; 32]);
        assert_eq!(view.sccp_anchor_chunks().len(), 2);
    }
    restored.block_and_revert().commit();
    let reverted = encoded(&restored);
    let mut restarted = World::default();
    restore(&reverted, &mut restarted).expect("restore the reverted envelope");
    assert_eq!(encoded(&restarted), reverted);
}

#[test]
fn sccp_snapshot_requires_every_member_and_rejects_invalid_values() {
    let source = sccp_world();
    let value: json::Value = json::from_json(&encoded(&source)).expect("envelope JSON");
    let json::Value::Object(fields) = &value else {
        unreachable!()
    };
    for field in fields.keys() {
        let mut missing = value.clone();
        missing.as_object_mut().expect("object").remove(field);
        assert!(
            restore(
                &json::to_json(&missing).expect("JSON"),
                &mut World::default()
            )
            .is_err(),
            "{field}"
        );
    }
    let mut target = World::default();
    let before = encoded(&target);
    let mut parameters = SccpParametersV1::taira_default();
    parameters.max_exempt_transactions_per_block = 0;
    let bad_parameters = json::to_value(&Some(parameters)).expect("JSON");
    let bad_history = json::to_value(&SccpHistoryStateV1 {
        size: 3,
        peaks: vec![[1; 32]],
    })
    .expect("JSON");
    let bad_anchors = json::to_value(&vec![sample_anchor(1); 4097]).expect("JSON");
    let bad_nonce = json::to_value(&Some([0_u8; 32])).expect("JSON");
    for (field, bad) in [
        ("sccp_parameters", bad_parameters),
        ("sccp_history", bad_history),
        ("sccp_reset_nonce", bad_nonce),
        ("sccp_anchor_open", bad_anchors),
    ] {
        for member in ["revert", "blocks"] {
            let mut malformed = value.clone();
            let envelope = malformed
                .as_object_mut()
                .expect("object")
                .get_mut(field)
                .expect("member")
                .as_object_mut()
                .expect("cell envelope");
            envelope.insert(member.into(), bad.clone());
            assert!(
                restore(&json::to_json(&malformed).expect("JSON"), &mut target).is_err(),
                "{field}.{member}"
            );
            assert_eq!(
                encoded(&target),
                before,
                "restore is atomic on {field} failure"
            );
        }
    }
}

#[test]
fn sccp_snapshot_rejects_retired_and_unknown_members_without_publication() {
    let budget = AllocationBudget::new(16 * 1024 * 1024);
    let source = sccp_world();
    let value: json::Value = json::from_json(&encoded(&source)).expect("envelope JSON");
    let mut target =
        world_with(|block| populate_every_sccp_map(block, 3, &DEFAULT_TEST_NETWORK_ID, &budget));
    let before = encoded(&target);
    assert_ne!(
        before,
        encoded(&source),
        "the destination has distinct retained State"
    );
    for field in [
        "sccp_bridge_keys",
        "sccp_bridge_key_owners",
        "sccp_rosters",
        "sccp_roster_current",
        "sccp_heartbeat_marker",
        "sccp_attestation_subjects",
        "sccp_attestation_status",
        "sccp_attestation_signatures",
        "sccp_attestation_faults",
        "sccp_member_last_signed",
        "sccp_handoff_stalled",
        "sccp_prune_cursor",
        "sccp_unrecognized_member",
    ] {
        let mut malformed = value.clone();
        assert!(
            malformed
                .as_object_mut()
                .expect("object")
                .insert(field.into(), json::Value::Null)
                .is_none(),
            "{field} must not belong to the current envelope"
        );
        let error = restore(&json::to_json(&malformed).expect("JSON"), &mut target)
            .expect_err("an unknown field must never restore as current State");
        assert!(error.to_string().contains(field), "{field}: {error}");
        assert_eq!(
            encoded(&target),
            before,
            "{field}: refusal leaves State unchanged"
        );
    }
}

/// Return a World whose only SCCP content is one entry `write` puts directly into the overlay,
/// bypassing the `store` funnel that would refuse it.
fn world_with(write: impl FnOnce(&mut WorldBlock<'_>)) -> World {
    let world = World::default();
    {
        let mut block = world.block();
        write(&mut block);
        block.commit();
    }
    world
}

#[test]
fn sccp_snapshot_rejects_every_storage_invariant_violation() {
    use crate::smartcontracts::isi::sccp::test_support::sample_route;
    use iroha_data_model::sccp::{
        control::SCCP_FIRST_CONTROL_NONCE_V1, params::SCCP_MESSAGES_MAX_PER_BLOCK_V1,
    };
    let network = SccpNetworkV1::EthereumMainnet;
    let control_key = (network, 1, SCCP_FIRST_CONTROL_NONCE_V1);
    let control = |commitment_index| SccpControlRecordV1 {
        track: 1,
        parliament_paused: true,
        fast_pause_until_ms: 0,
        height: 4,
        commitment_index,
        leaf: [1; 32],
        certificate_id: [1; 32],
        effect_hash: [5; 32],
    };
    // Controls are permanent. A valid neighbour must retain the word,
    // the exact control hash and the deployment's post-control state.
    let valid_control = || {
        use iroha_sccp::v1::control::{ControlLeafV1, control_leaf};
        world_with(|block| {
            let mut route = sample_route(network);
            let revision = route.revisions.get_mut(&1).unwrap();
            let word = revision.destination_word;
            let mut row = control(0);
            revision.destination_paused = row.parliament_paused;
            revision.next_control_nonce += 1;
            row.leaf = control_leaf(
                DEFAULT_TEST_NETWORK_ID.as_bytes(),
                network,
                &word,
                &ControlLeafV1 {
                    route_revision: 1,
                    control_nonce: control_key.2,
                    track: row.track,
                    parliament_paused: u8::from(row.parliament_paused),
                    fast_pause_until_ms: row.fast_pause_until_ms,
                    certificate_id: row.certificate_id,
                    effect_hash: row.effect_hash,
                },
            )
            .unwrap();
            block.sccp_control_messages.insert(control_key, row);
            block.sccp_destination_words.insert(word, (network, 1));
            block.sccp_routes.insert(network, route);
        })
    };
    let profile_activation = |profile_hash| SccpLcProfileActivationV1 {
        profile_hash,
        activation_height: 9,
        proposal_id: [1; 32],
    };
    let commitment = |message_count| SccpBlockCommitmentV1 {
        root: [1; 32],
        message_count,
        history_index: 0,
    };
    let mut cases: Vec<(&str, World, World)> = vec![
        (
            "sccp_block_leaves",
            world_with(|block| {
                block.sccp_block_leaves.insert(
                    (4, SCCP_MESSAGES_MAX_PER_BLOCK_V1),
                    SccpLeafRefV1::transfer([1; 32]),
                );
            }),
            world_with(|block| {
                block.sccp_block_leaves.insert(
                    (4, SCCP_MESSAGES_MAX_PER_BLOCK_V1 - 1),
                    SccpLeafRefV1::transfer([1; 32]),
                );
            }),
        ),
        (
            "sccp_block_commitments",
            world_with(|block| {
                block.sccp_block_commitments.insert(4, commitment(0));
            }),
            world_with(|block| {
                block
                    .sccp_block_commitments
                    .insert(4, commitment(SCCP_MESSAGES_MAX_PER_BLOCK_V1));
            }),
        ),
        (
            "sccp_block_commitments",
            world_with(|block| {
                block
                    .sccp_block_commitments
                    .insert(4, commitment(SCCP_MESSAGES_MAX_PER_BLOCK_V1 + 1));
            }),
            world_with(|block| {
                block.sccp_block_commitments.insert(4, commitment(1));
            }),
        ),
        (
            "sccp_control_messages",
            world_with(|block| {
                block
                    .sccp_control_messages
                    .insert(control_key, control(SCCP_MESSAGES_MAX_PER_BLOCK_V1));
            }),
            valid_control(),
        ),
        (
            "sccp_routes",
            world_with(|block| {
                block
                    .sccp_routes
                    .insert(SccpNetworkV1::BscMainnet, sample_route(network));
            }),
            world_with(|block| {
                let route = sample_route(network);
                block
                    .sccp_destination_words
                    .insert(route.revisions[&1].destination_word, (network, 1));
                block.sccp_routes.insert(network, route);
            }),
        ),
        (
            "sccp_governance_revisions",
            world_with(|block| {
                block
                    .sccp_governance_revisions
                    .insert(SccpGovernanceSubjectV1::Parameters, 0);
            }),
            world_with(|block| {
                block
                    .sccp_governance_revisions
                    .insert(SccpGovernanceSubjectV1::Parameters, 1);
            }),
        ),
        (
            "sccp_pending_counts",
            world_with(|block| {
                block.sccp_pending_counts.insert((network, 1), (0, 0));
            }),
            world_with(|block| {
                let route = sample_route(network);
                block
                    .sccp_destination_words
                    .insert(route.revisions[&1].destination_word, (network, 1));
                block.sccp_routes.insert(network, route);
                block.sccp_pending_counts.insert((network, 1), (0, 1));
                block
                    .sccp_outbound_messages
                    .insert([2; 32], refund_record(5, true));
                block
                    .sccp_pending_refund_amount
                    .try_insert_admitted((network, 1), 5)
                    .unwrap();
            }),
        ),
        (
            "sccp_light_client_profiles",
            world_with(|block| {
                block
                    .sccp_light_client_profiles
                    .insert((network, 1), profile_activation([1; 32]));
            }),
            world_with(|block| {
                block
                    .sccp_light_client_profiles
                    .insert((network, 2), profile_activation([1; 32]));
            }),
        ),
        (
            "sccp_light_client_profiles",
            world_with(|block| {
                block
                    .sccp_light_client_profiles
                    .insert((network, 2), profile_activation([0; 32]));
            }),
            world_with(|block| {
                block
                    .sccp_light_client_profiles
                    .insert((network, 3), profile_activation([2; 32]));
            }),
        ),
        (
            "sccp_light_client_profiles",
            world_with(|block| {
                block
                    .sccp_light_client_profiles
                    .insert((SccpNetworkV1::SoraTaira, 2), profile_activation([1; 32]));
            }),
            world_with(|block| {
                block
                    .sccp_light_client_profiles
                    .insert((SccpNetworkV1::TonMainnet, 2), profile_activation([1; 32]));
            }),
        ),
    ];
    // Native cause and key constraints apply equally to current and undo entries.
    for (key, record) in [
        ((network, 0, SCCP_FIRST_CONTROL_NONCE_V1), control(0)),
        ((network, 1, 0), control(0)),
        (
            (SccpNetworkV1::SoraTaira, 1, SCCP_FIRST_CONTROL_NONCE_V1),
            control(0),
        ),
        (
            control_key,
            SccpControlRecordV1 {
                track: 0,
                ..control(0)
            },
        ),
        (
            control_key,
            SccpControlRecordV1 {
                track: 2,
                ..control(0)
            },
        ),
        (
            control_key,
            SccpControlRecordV1 {
                certificate_id: [0; 32],
                ..control(0)
            },
        ),
        (
            control_key,
            SccpControlRecordV1 {
                effect_hash: [0; 32],
                ..control(0)
            },
        ),
    ] {
        cases.push((
            "sccp_control_messages",
            world_with(|block| {
                block.sccp_control_messages.insert(key, record);
            }),
            valid_control(),
        ));
    }
    for (field, invalid, valid) in cases {
        let mut target = World::default();
        let before = encoded(&target);
        let error = restore(&encoded(&invalid), &mut target)
            .expect_err("an entry that breaks its stored invariant never restores");
        assert!(error.to_string().contains(field), "{field}: {error}");
        assert_eq!(
            encoded(&target),
            before,
            "restore is atomic on {field} failure"
        );
        let mut malformed_undo: json::Value = json::from_json(&encoded(&valid)).expect("JSON");
        let invalid_value: json::Value = json::from_json(&encoded(&invalid)).expect("JSON");
        let bad_entries = invalid_value.as_object().expect("object")[field]
            .as_object()
            .expect("map envelope")["blocks"]
            .clone();
        malformed_undo
            .as_object_mut()
            .expect("object")
            .get_mut(field)
            .expect("field")
            .as_object_mut()
            .expect("map envelope")
            .insert("revert".into(), bad_entries);
        let error = restore(&json::to_json(&malformed_undo).expect("JSON"), &mut target)
            .expect_err("invalid undo entries never restore behind valid current entries");
        assert!(error.to_string().contains(field), "{field}: {error}");
        assert_eq!(encoded(&target), before, "undo failure is atomic: {field}");
        let text = encoded(&valid);
        restore(&text, &mut target).unwrap_or_else(|error| panic!("{field}: {error}"));
        assert_eq!(
            encoded(&target),
            text,
            "{field}: the valid neighbour restores"
        );
    }
}

#[test]
fn generation_and_anchor_snapshot_refusals_preserve_distinct_destination_state() {
    use crate::smartcontracts::isi::sccp::test_support::sample_generation;
    let budget = AllocationBudget::new(16 * 1024 * 1024);
    let mut target =
        world_with(|block| populate_every_sccp_map(block, 3, &DEFAULT_TEST_NETWORK_ID, &budget));
    let before = encoded(&target);
    let source: json::Value = json::from_json(&encoded(&sccp_world())).unwrap();
    fn record(key: u64, value: &impl norito::codec::Encode) -> json::Value {
        // Canonical DTO mutation never manufactures an invalid retained runtime owner.
        norito::json!({
            "key": {"encoded_hex": (hex::encode(key.encode()))},
            "value": {"encoded_hex": (hex::encode(value.encode()))}
        })
    }
    let mut bad_generation = sample_generation(1);
    bad_generation.deadline_ms += 1;
    let bad_record = json::Value::Array(vec![record(1_u64, &bad_generation)]);
    let mut bad_members = sample_generation(1);
    bad_members.members.pop();
    let bad_members = json::Value::Array(vec![record(1_u64, &bad_members)]);
    let mut bad_root = sample_generation(1);
    bad_root.committee_root[0] ^= 1;
    let bad_root = json::Value::Array(vec![record(1_u64, &bad_root)]);
    let bad_key = json::Value::Array(vec![record(2_u64, &sample_generation(1))]);
    let bad_chunk = json::Value::Array(vec![record(u64::MAX, &[3_u8; 32])]);
    let bad_open = json::to_value(&vec![
        SccpAnchorV1 {
            core_hash: [1; 32],
            result: [2; 32],
        };
        SCCP_ANCHOR_CHUNK_SIZE_V1
    ])
    .unwrap();
    for (field, bad) in [
        ("sccp_committee_generations", bad_record),
        ("sccp_committee_generations", bad_members),
        ("sccp_committee_generations", bad_root),
        ("sccp_committee_generations", bad_key),
        ("sccp_anchor_chunks", bad_chunk),
        ("sccp_anchor_open", bad_open),
    ] {
        for member in ["blocks", "revert"] {
            let mut malformed = source.clone();
            let value = if field == "sccp_anchor_open" && member == "revert" {
                norito::json!({"value": (bad.clone())})
            } else {
                bad.clone()
            };
            malformed
                .as_object_mut()
                .unwrap()
                .get_mut(field)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert(member.into(), value);
            let error = restore(&json::to_json(&malformed).unwrap(), &mut target)
                .expect_err("malformed canonical snapshot DTO");
            assert!(
                error.to_string().contains(field),
                "{field}.{member}: {error}"
            );
            assert_eq!(
                encoded(&target),
                before,
                "{field}.{member}: no partial publication"
            );
        }
    }
}

#[test]
fn snapshot_original_pool_refusal_preserves_destination_and_retries_exact_envelope() {
    let source = encoded(&sccp_world());
    let source_budget = AllocationBudget::new(16 * 1024 * 1024);
    let mut target = world_with(|block| {
        populate_every_sccp_map(block, 3, &DEFAULT_TEST_NETWORK_ID, &source_budget)
    });
    let before = encoded(&target);
    let budget = AllocationBudget::new(16 * 1024 * 1024);
    let blocker = budget.try_reserve_bytes(budget.limit_bytes()).unwrap();
    let expected = budget.reserved_bytes();
    let error = json::from_json::<SnapshotSccpState>(&source)
        .unwrap()
        .restore(&mut target, &budget, &DEFAULT_TEST_NETWORK_ID)
        .unwrap_err();
    let iroha_allocation::AllocationRefusal::Capacity {
        requested_bytes,
        reserved_bytes,
        limit_bytes,
        ..
    } = original_allocation_refusal(&error).clone()
    else {
        panic!("original complete graph refusal: {error:?}");
    };
    assert!(requested_bytes > 0);
    assert_eq!(reserved_bytes, expected);
    assert_eq!(limit_bytes, budget.limit_bytes());
    assert_eq!(budget.reserved_bytes(), expected);
    assert_eq!(encoded(&target), before);
    drop(blocker);
    json::from_json::<SnapshotSccpState>(&source)
        .unwrap()
        .restore(&mut target, &budget, &DEFAULT_TEST_NETWORK_ID)
        .unwrap();
    assert_eq!(encoded(&target), source);
    assert!(budget.reserved_bytes() > 0);
}

#[test]
fn pause_snapshot_rejects_malformed_current_and_undo_without_publication() {
    use crate::smartcontracts::isi::sccp::test_support::{
        sample_fast_pause, sample_fast_pause_round, sample_pause_panel,
    };
    use norito::codec::Encode;
    fn row(key: &impl Encode, value: &impl Encode) -> json::Value {
        norito::json!({"key": {"encoded_hex": (hex::encode(key.encode()))}, "value": {"encoded_hex": (hex::encode(value.encode()))}})
    }
    let original = encoded(&sccp_world());
    let source: json::Value = json::from_json(&original).unwrap();
    let budget = AllocationBudget::new(16 * 1024 * 1024);
    let mut target =
        world_with(|block| populate_every_sccp_map(block, 3, &DEFAULT_TEST_NETWORK_ID, &budget));
    let before = encoded(&target);
    let mut pause = sample_fast_pause(1);
    pause.until_ms = pause.enacted_at_ms;
    let mut round = sample_fast_pause_round(1);
    round.endorsers.clear();
    let mut panel = sample_pause_panel(1);
    panel.accept_until_ms = panel.term_ends_at_ms + 1;
    let network = SccpNetworkV1::EthereumMainnet;
    for (field, bad) in [
        (
            "sccp_fast_pauses",
            json::Value::Array(vec![row(&network, &pause)]),
        ),
        (
            "sccp_fast_pauses",
            json::Value::Array(vec![row(&SccpNetworkV1::SoraTaira, &sample_fast_pause(1))]),
        ),
        (
            "sccp_fast_pause_rounds",
            json::Value::Array(vec![row(&(network, SccpPanelRoleV1::Primary), &round)]),
        ),
        (
            "sccp_fast_pause_suspended_until_ms",
            json::Value::Array(vec![row(&network, &0_u64)]),
        ),
        ("sccp_pause_panel", json::to_value(&Some(panel)).unwrap()),
    ] {
        for member in ["blocks", "revert"] {
            let mut malformed = source.clone();
            let bad = if field == "sccp_pause_panel" && member == "revert" {
                norito::json!({"value": (bad.clone())})
            } else {
                bad.clone()
            };
            malformed
                .as_object_mut()
                .unwrap()
                .get_mut(field)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert(member.into(), bad);
            let error = restore(&json::to_json(&malformed).unwrap(), &mut target)
                .expect_err("invalid current/undo pause DTO");
            assert!(
                error.to_string().contains(field),
                "{field}.{member}: {error}"
            );
            assert_eq!(
                encoded(&target),
                before,
                "{field}.{member} did not publish any prefix"
            );
        }
    }
    restore(&original, &mut target).unwrap();
    assert_eq!(encoded(&target), original);
}

#[test]
fn pause_snapshot_admits_complete_current_and_undo_graph_once_and_holds_final_readers() {
    // This test advances the process-global collector and requires its actual
    // grace period; unrelated reader pins must not govern the timeout.
    if crate::unit_test_support::run_in_isolated_harness(
        "state::sccp_snapshot_state::tests::pause_snapshot_admits_complete_current_and_undo_graph_once_and_holds_final_readers",
    ) {
        return;
    }
    // Cell values remain charged until the original EBR generation is reclaimed.
    // Advancing that real collector is distinct from dropping shared payload readers.
    fn collect_until(budget: &AllocationBudget, expected: usize) {
        let deadline = std::time::Instant::now() + crate::unit_test_support::HANG_LIMIT;
        while budget.reserved_bytes() != expected {
            assert!(
                std::time::Instant::now() < deadline,
                "original SCCP snapshot retirement {} != {expected}",
                budget.reserved_bytes(),
            );
            crossbeam_epoch::pin().flush();
            std::thread::yield_now();
        }
    }
    let source = encoded(&sccp_world());
    let measured = AllocationBudget::new(16 * 1024 * 1024);
    let mut world = World::default();
    json::from_json::<SnapshotSccpState>(&source)
        .unwrap()
        .restore(&mut world, &measured, &DEFAULT_TEST_NETWORK_ID)
        .unwrap();
    let bytes = measured.reserved_bytes();
    let peak_bytes = measured.peak_reserved_bytes();
    assert!(bytes > 0);
    assert!(peak_bytes >= bytes);
    let retirement_pin = crossbeam_epoch::pin();
    drop(world);
    retirement_pin.flush();
    assert!(
        measured.reserved_bytes() > 0,
        "current and undo Cell graphs stay charged while their epoch is pinned"
    );
    drop(retirement_pin);
    collect_until(&measured, 0);
    assert_eq!(measured.reserved_bytes(), 0);
    // Generation records restore directly under the pool before the remaining aggregate
    // graph is admitted. Any local failure must retire all private owners and publish nothing.
    let mut target = World::default();
    let before = encoded(&target);
    let probe = AllocationBudget::new(0);
    let error = json::from_json::<SnapshotSccpState>(&source)
        .unwrap()
        .restore(&mut target, &probe, &DEFAULT_TEST_NETWORK_ID)
        .unwrap_err();
    let AllocationRefusal::ExceedsLimit {
        requested_bytes: first_bytes,
        limit_bytes: 0,
    } = original_allocation_refusal(&error).clone()
    else {
        panic!("first original owner must refuse before allocating: {error:?}");
    };
    assert!(first_bytes > 0 && first_bytes < bytes);
    assert_eq!(probe.reserved_bytes(), 0);
    assert_eq!(encoded(&target), before);
    let refused_budget = AllocationBudget::new(first_bytes);
    let blocker = refused_budget.try_reserve_bytes(1).unwrap();
    let error = json::from_json::<SnapshotSccpState>(&source)
        .unwrap()
        .restore(&mut target, &refused_budget, &DEFAULT_TEST_NETWORK_ID)
        .unwrap_err();
    let AllocationRefusal::Capacity {
        requested_bytes,
        reserved_bytes,
        limit_bytes,
        ..
    } = original_allocation_refusal(&error).clone()
    else {
        panic!("original owner capacity refusal: {error:?}");
    };
    assert_eq!(
        (requested_bytes, reserved_bytes, limit_bytes),
        (first_bytes, 1, first_bytes)
    );
    assert_eq!(
        refused_budget.reserved_bytes(),
        1,
        "refused restoration retains no private prefix"
    );
    assert_eq!(encoded(&target), before);
    drop(blocker);
    let error = json::from_json::<SnapshotSccpState>(&source)
        .unwrap()
        .restore(&mut target, &refused_budget, &DEFAULT_TEST_NETWORK_ID)
        .unwrap_err();
    assert!(matches!(
        original_allocation_refusal(&error),
        AllocationRefusal::Capacity { .. } | AllocationRefusal::ExceedsLimit { .. }
    ));
    collect_until(&refused_budget, 0);
    assert_eq!(
        encoded(&target),
        before,
        "later original admission publishes no prefix"
    );
    // Restore must fund the measured overlap of old/new private map generations;
    // retained bytes alone exclude those transient original owners.
    let budget = AllocationBudget::new(peak_bytes);
    json::from_json::<SnapshotSccpState>(&source)
        .unwrap()
        .restore(&mut target, &budget, &DEFAULT_TEST_NETWORK_ID)
        .unwrap();
    assert_eq!(budget.reserved_bytes(), bytes);
    assert_eq!(encoded(&target), source);
    let readers = {
        let view = target.view();
        (
            view.sccp_fast_pauses().iter().next().unwrap().1.clone(),
            view.sccp_fast_pause_rounds()
                .iter()
                .next()
                .unwrap()
                .1
                .clone(),
            view.sccp_pause_panel().as_ref().unwrap().clone(),
        )
    };
    // Round and panel storage use immutable ordered buffers rather than Model maps.
    // Measure their actual current records through the canonical snapshot projection.
    let reader_bytes = {
        let round: SccpFastPauseRoundV1 =
            json::from_json(&json::to_json(&readers.1).unwrap()).unwrap();
        let panel: SccpPausePanelV1 = json::from_json(&json::to_json(&readers.2).unwrap()).unwrap();
        RetainedSccpFastPause::admission_demand(&readers.0).unwrap()
            + RetainedSccpFastPauseRound::admission_demand(&round).unwrap()
            + RetainedSccpPausePanel::admission_demand(&panel).unwrap()
    };
    drop(target);
    collect_until(&budget, reader_bytes);
    assert_eq!(budget.reserved_bytes(), reader_bytes);
    assert!(
        budget.reserved_bytes() > 0,
        "external current readers retain their actual graphs"
    );
    assert!(
        budget.reserved_bytes() < bytes,
        "unreferenced undo and other graphs retired"
    );
    drop(readers);
    assert_eq!(budget.reserved_bytes(), 0);
}

#[test]
fn destination_pending_index_restores_current_and_exact_predecessor_generations() {
    use crate::smartcontracts::isi::sccp::test_support::sample_generation;
    use iroha_data_model::sccp::generation::SccpGenerationEndV1;

    let budget = AllocationBudget::new(16 * 1024 * 1024);
    let ended = |seed| {
        let mut record = RetainedSccpGeneration::admit(&sample_generation(seed), &budget).unwrap();
        record.end = Some(SccpGenerationEndV1 {
            end_height: 10,
            end_timestamp_ms: 10_000,
            next_committee_root: record.committee_root,
            successor_validity_ms: record.validity_ms,
        });
        record
    };
    let pending_one = ended(1);
    let mut cleared_one = pending_one.clone();
    cleared_one.dest_cleared_lc = Some(5_000);
    let active_three = RetainedSccpGeneration::admit(&sample_generation(3), &budget).unwrap();
    let mut world = World::default();
    world.sccp_committee_generations = CommitteeStorage::try_restore_admitted(
        world.sccp_committee_generations.allocation_budget().clone(),
        |current, undo| {
            for (id, record) in [(1, cleared_one), (2, ended(2)), (3, ended(3))] {
                current(id, record)?;
            }
            for (id, record) in [(1, Some(pending_one)), (2, None), (3, Some(active_three))] {
                undo(id, record)?;
            }
            Ok::<(), mv::storage::AdmittedStorageError>(())
        },
    )
    .unwrap();
    world.sccp_destination_pending_generations =
        destination_pending_index(&world.sccp_committee_generations);
    let mut restored = World::default();
    restore(&encoded(&world), &mut restored).unwrap();
    assert_eq!(
        restored
            .sccp_destination_pending_generations
            .view()
            .iter()
            .map(|(id, ())| *id)
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
    {
        let reverted = restored.block_and_revert();
        assert_eq!(
            reverted
                .sccp_destination_pending_generations
                .iter()
                .map(|(id, ())| *id)
                .collect::<Vec<_>>(),
            vec![1]
        );
        assert!(reverted.sccp_committee_generations.get(&2).is_none());
        assert!(
            reverted
                .sccp_committee_generations
                .get(&3)
                .unwrap()
                .end
                .is_none()
        );
    }
    let mut advanced = restored.block();
    advanced.sccp_destination_pending_generations.remove(2);
    drop(advanced);
    assert_eq!(
        restored.sccp_destination_pending_generations.view().len(),
        2,
        "discarding a transaction preserves the committed work index"
    );
}
