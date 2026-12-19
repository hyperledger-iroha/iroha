//! Retained native offence, monotone attestation and permanent quarantine controls.

use super::*;
use crate::smartcontracts::isi::sccp::{
    forgery::{
        execute_forgery,
        tests::{future, keys, recovery_chain},
    },
    governance::enact,
    registry,
    test_support::{blank_state, header, install_generation, sample_generation_at, sample_route},
    voids::{SccpProvenVoidV1, apply_void},
};
use crate::state::StateReadOnly;
use iroha_data_model::{
    block::BlockHeader,
    bridge::SccpNetworkV1,
    sccp::{
        governance::{SccpGovernanceActionV1, SccpGovernanceProposalV1, SccpGovernanceSubjectV1},
        outbound::SccpVoidKindV1,
        registry::SccpRouteActivationV1,
    },
};
use std::num::NonZeroU64;

const S0: iroha_data_model::governance::GovernanceAnchorV1 =
    iroha_data_model::governance::GovernanceAnchorV1 {
        height: 1,
        position: 0,
        timestamp_ms: 1,
    };

const NETWORK: SccpNetworkV1 = SccpNetworkV1::EthereumMainnet;

fn attest_action(at: SccpDeploymentProgressV1) -> SccpAttestDeploymentProgressActionV1 {
    SccpAttestDeploymentProgressActionV1 {
        network: NETWORK,
        revision: 1,
        at,
    }
}

#[test]
fn profile_transition_applies_a_frozen_void_but_waits_to_authenticate_progress() {
    use crate::smartcontracts::isi::sccp::{risk, test_support::exposure_client};
    use iroha_data_model::sccp::light_client::SccpLcProfileActivationV1;

    let state = blank_state();
    crate::runtime::activate_additions_for_testing(&state.world, "iroha.sccp.risk.v1").unwrap();
    let subject = SccpGovernanceSubjectV1::LightClient(NETWORK);
    for (height, available) in [(5, false), (6, true)] {
        let mut block = state.block(header(height));
        let mut stx = block.transaction();
        store::routes::insert(&mut stx, NETWORK, sample_route(NETWORK)).unwrap();
        registry::set_activation(&mut stx, NETWORK, 1, SccpRouteActivationV1::Bidirectional)
            .unwrap();
        assert_eq!(light_clients::progress_revision(&stx, NETWORK), None);
        store::light_clients::insert(&mut stx, NETWORK, exposure_client(NETWORK)).unwrap();
        assert_eq!(light_clients::progress_revision(&stx, NETWORK), None);
        store::set_governance_revision(&mut stx, subject, 2);
        let activation = SccpLcProfileActivationV1 {
            activation_height: 6,
            profile_hash: [3; 32],
            proposal_id: [4; 32],
        };
        store::light_client_profiles::insert(&mut stx, (SccpNetworkV1::BscMainnet, 2), activation)
            .unwrap();
        assert_eq!(light_clients::progress_revision(&stx, NETWORK), Some(2));
        store::light_client_profiles::insert(&mut stx, (NETWORK, 2), activation).unwrap();
        assert_eq!(
            light_clients::progress_revision(&stx, NETWORK),
            available.then_some(2)
        );

        // Drive the effects of an already authenticated void. Its ordinary effects
        // survive the transition even though a reproof is needed for the review.
        apply_void(
            &mut stx,
            NETWORK,
            1,
            SccpProvenVoidV1 {
                kind: SccpVoidKindV1::Frozen,
                first_nonce: 9,
                count: 1,
                message_id_or_zero: [0; 32],
            },
        )
        .unwrap();
        let revision = &store::routes::get(&*stx.world, &NETWORK).unwrap().revisions[&1];
        assert!(revision.destination_frozen);
        assert_eq!(revision.activation, SccpRouteActivationV1::InboundOnly);
        let row = risk::get(&*stx.world, (NETWORK, 1));
        assert_eq!(
            row.frozen_void_client_revision,
            if available { 2 } else { 0 }
        );
        let action = attest_action(SccpDeploymentProgressV1::Frozen);
        assert_eq!(attest(&mut stx, &action).is_ok(), available);
    }
}

#[test]
fn native_offence_release_and_later_attestation_never_lower_the_floor() {
    let chain = recovery_chain(1_000);
    let keys = keys();
    let evidence = future(&chain, &keys);
    let parent = chain.state().view().native_execution_tip().unwrap();
    let header = BlockHeader::new(
        NonZeroU64::new(parent.height() + 1).unwrap(),
        Some(parent.iroha_hash()),
        None,
        parent.creation_time_ms() + 1000,
        0,
    );
    let mut block = chain.state().block(header);
    let mut stx = block.transaction_for_callback_testing();
    store::routes::insert(&mut stx, NETWORK, sample_route(NETWORK)).unwrap();
    registry::set_activation(&mut stx, NETWORK, 1, SccpRouteActivationV1::Bidirectional).unwrap();
    execute_forgery(&evidence, &mut stx).unwrap();
    let mut route = store::routes::get(&*stx.world, &NETWORK).unwrap().clone();
    assert!(route.revisions[&1].forgery_held(store::forgery_max_generation(&*stx.world)));
    let root = store::committee_generations::get(&*stx.world, &1)
        .unwrap()
        .committee_root;
    let events = stx.world.internal_event_buf.len();
    let proposal = SccpGovernanceProposalV1 {
        network_id: *stx.network_id(),
        base_revisions: Vec::new(),
        actions: vec![SccpGovernanceActionV1::AttestSccpDeploymentProgress(
            attest_action(SccpDeploymentProgressV1::Frozen),
        )],
    };
    assert!(attest(&mut stx, &attest_action(SccpDeploymentProgressV1::Frozen)).is_err());
    assert_eq!(store::routes::get(&*stx.world, &NETWORK), Some(&route));
    assert_eq!(stx.world.internal_event_buf.len(), events);
    let subject = SccpGovernanceSubjectV1::LightClient(NETWORK);
    store::set_governance_revision(&mut stx, subject.clone(), 1);
    store::light_clients::insert(
        &mut stx,
        NETWORK,
        crate::smartcontracts::isi::sccp::test_support::exposure_client(NETWORK),
    )
    .unwrap();
    // A clean expired deployment may void an unused nonce even with no queued
    // outbound. Apply the verified event and require separate clean-history review.
    apply_void(
        &mut stx,
        NETWORK,
        1,
        SccpProvenVoidV1 {
            kind: SccpVoidKindV1::Frozen,
            first_nonce: 9,
            count: 1,
            message_id_or_zero: [0; 32],
        },
    )
    .unwrap();
    let frozen = &store::routes::get(&*stx.world, &NETWORK).unwrap().revisions[&1];
    assert!(frozen.destination_frozen);
    assert_eq!(frozen.activation, SccpRouteActivationV1::InboundOnly);
    assert!(frozen.forgery_held(store::forgery_max_generation(&*stx.world)));
    let events = stx.world.internal_event_buf.len();
    store::set_governance_revision(&mut stx, subject, 2);
    attest(&mut stx, &attest_action(SccpDeploymentProgressV1::Frozen))
        .expect_err("replacement must authenticate the frozen void");
    let refresh = |stx: &mut StateTransaction<'_, '_>| {
        apply_void(
            stx,
            NETWORK,
            1,
            SccpProvenVoidV1 {
                kind: SccpVoidKindV1::Frozen,
                first_nonce: 9,
                count: 1,
                message_id_or_zero: [0; 32],
            },
        )
    };
    refresh(&mut stx).expect("reauthentication changes only proof provenance");
    refresh(&mut stx).expect_err("no repeat within one revision");
    assert_eq!(stx.world.internal_event_buf.len(), events);
    enact(&mut stx, [1; 32], [2; 32], S0, &proposal).unwrap();
    route = store::routes::get(&*stx.world, &NETWORK).unwrap().clone();
    assert_eq!(route.revisions[&1].forgery_floor, u64::MAX);
    assert!(!route.revisions[&1].forgery_held(store::forgery_max_generation(&*stx.world)));
    assert!(stx.world.internal_event_buf.len() > events);
    attest(
        &mut stx,
        &attest_action(SccpDeploymentProgressV1::Generation {
            generation: 1,
            committee_root: root,
        }),
    )
    .unwrap();
    assert_eq!(
        store::routes::get(&*stx.world, &NETWORK).unwrap().revisions[&1].forgery_floor,
        u64::MAX,
        "SCCP attestation must never lower the retained forgery floor"
    );
}

#[test]
fn attestation_authenticates_generation_root_and_refuses_unknown_revision() {
    let state = blank_state();
    crate::runtime::activate_additions_for_testing(&state.world, "iroha.sccp.risk.v1").unwrap();
    let mut block = state.block(header(5));
    let mut stx = block.transaction();
    store::routes::insert(&mut stx, NETWORK, sample_route(NETWORK)).unwrap();
    let generation = sample_generation_at(1, 1);
    install_generation(&mut stx, 1, &(generation)).unwrap();
    store::committee_current::set(&mut stx, 1);
    let before = store::routes::get(&*stx.world, &NETWORK).unwrap().clone();
    let events = stx.world.internal_event_buf.len();
    for at in [
        SccpDeploymentProgressV1::Generation {
            generation: 0,
            committee_root: generation.committee_root,
        },
        SccpDeploymentProgressV1::Generation {
            generation: 2,
            committee_root: generation.committee_root,
        },
        SccpDeploymentProgressV1::Generation {
            generation: 1,
            committee_root: [0x55; 32],
        },
    ] {
        assert!(attest(&mut stx, &attest_action(at)).is_err());
        assert_eq!(store::routes::get(&*stx.world, &NETWORK), Some(&before));
        assert_eq!(stx.world.internal_event_buf.len(), events);
    }
    let mut unknown = attest_action(SccpDeploymentProgressV1::Frozen);
    unknown.revision = 99;
    assert!(attest(&mut stx, &unknown).is_err());
    store::committee_current::set(&mut stx, 2);
    assert!(
        attest(
            &mut stx,
            &attest_action(SccpDeploymentProgressV1::Generation {
                generation: 2,
                committee_root: [0x55; 32]
            })
        )
        .is_err()
    );
    assert_eq!(store::routes::get(&*stx.world, &NETWORK), Some(&before));
    let later = sample_generation_at(2, 2);
    install_generation(&mut stx, 2, &later).unwrap();
    let error = attest(
        &mut stx,
        &attest_action(SccpDeploymentProgressV1::Generation {
            generation: 2,
            committee_root: later.committee_root,
        }),
    )
    .expect_err("even a genuine Taira root does not prove installation");
    assert!(error.to_string().contains("proven rotation"), "{error}");
    assert_eq!(store::routes::get(&*stx.world, &NETWORK), Some(&before));
    assert_eq!(stx.world.internal_event_buf.len(), events);
    use crate::smartcontracts::isi::sccp::{risk, test_support::sample_pin};
    let action = attest_action(SccpDeploymentProgressV1::Generation {
        generation: 2,
        committee_root: later.committee_root,
    });
    let mut row = risk::get(&*stx.world, (NETWORK, 1));
    let subject = SccpGovernanceSubjectV1::LightClient(NETWORK);
    store::set_governance_revision(&mut stx, subject.clone(), 1);
    let mut client = crate::smartcontracts::isi::sccp::test_support::exposure_client(NETWORK);
    store::light_clients::insert(&mut stx, NETWORK, client).unwrap();
    row.rotation_client_revision = 1;
    let mut pin = sample_pin(&later);
    pin.start_height += 1;
    row.proven_rotation = Some(pin);
    risk::put(&mut stx, (NETWORK, 1), row).unwrap();
    attest(&mut stx, &action).expect_err("wrong handoff height");
    pin = sample_pin(&later);
    pin.until_ms += 1;
    row.proven_rotation = Some(pin);
    risk::put(&mut stx, (NETWORK, 1), row).unwrap();
    attest(&mut stx, &action).expect_err("a destination cannot extend the original deadline");
    row.proven_rotation = Some(sample_pin(&later));
    risk::put(&mut stx, (NETWORK, 1), row).unwrap();
    let mut resync = later.clone();
    resync.cause = iroha_data_model::sccp::generation::SccpGenerationCauseV1::Resync;
    install_generation(&mut stx, 2, &resync).unwrap();
    attest(&mut stx, &action).expect_err("resync has no certified installing handoff");
    resync.cause = iroha_data_model::sccp::generation::SccpGenerationCauseV1::KeyChange;
    install_generation(&mut stx, 2, &resync).unwrap();
    attest(&mut stx, &action).expect_err("same-root handoff cannot be a key change");
    install_generation(&mut stx, 2, &later).unwrap();
    assert_eq!(store::routes::get(&*stx.world, &NETWORK), Some(&before));
    client.frozen = Some(
        iroha_data_model::sccp::light_client::SccpLcFreezeReasonV1::Parliament(
            iroha_data_model::sccp::light_client::SccpLcParliamentFreezeV1 {
                proposal_id: [1; 32],
            },
        ),
    );
    store::light_clients::insert(&mut stx, NETWORK, client).unwrap();
    attest(&mut stx, &action).expect_err("frozen client cannot establish progress");
    client.frozen = None;
    store::light_clients::insert(&mut stx, NETWORK, client).unwrap();
    store::set_governance_revision(&mut stx, subject, 2);
    attest(&mut stx, &action).expect_err("new verifier must reauthenticate progress");
    let newest = sample_generation_at(3, 3);
    install_generation(&mut stx, 3, &newest).unwrap();
    store::committee_current::set(&mut stx, 3);
    row.proven_rotation = Some(sample_pin(&newest));
    row.rotation_client_revision = 2;
    risk::put(&mut stx, (NETWORK, 1), row).unwrap();
    attest(&mut stx, &action).expect("later proof supports only the reviewed floor");
    assert_eq!(
        store::routes::get(&*stx.world, &NETWORK).unwrap().revisions[&1].forgery_floor,
        2
    );
}

#[test]
fn quarantine_retains_its_original_cause_across_replays_and_progress() {
    let state = blank_state();
    crate::runtime::activate_additions_for_testing(&state.world, "iroha.sccp.risk.v1").unwrap();
    let mut block = state.block(header(5));
    let mut stx = block.transaction();
    store::routes::insert(&mut stx, NETWORK, sample_route(NETWORK)).unwrap();
    let target = SccpRouteRevisionActionV1 {
        network: NETWORK,
        revision: 1,
    };
    quarantine(&mut stx, target, ControlCauseV1::for_test([1; 32], [2; 32])).unwrap();
    let original = store::routes::get(&*stx.world, &NETWORK).unwrap().revisions[&1].quarantine;
    assert_eq!(
        original,
        Some(SccpQuarantineV1 {
            certificate_id: [1; 32],
            since_height: 5
        })
    );
    let events = stx.world.internal_event_buf.len();
    quarantine(&mut stx, target, ControlCauseV1::for_test([3; 32], [4; 32])).unwrap();
    assert_eq!(
        store::routes::get(&*stx.world, &NETWORK).unwrap().revisions[&1].quarantine,
        original,
        "SCCP quarantine must preserve its original permanent cause"
    );
    assert_eq!(stx.world.internal_event_buf.len(), events);
    store::set_governance_revision(&mut stx, SccpGovernanceSubjectV1::LightClient(NETWORK), 1);
    store::light_clients::insert(
        &mut stx,
        NETWORK,
        crate::smartcontracts::isi::sccp::test_support::exposure_client(NETWORK),
    )
    .unwrap();
    apply_void(
        &mut stx,
        NETWORK,
        1,
        SccpProvenVoidV1 {
            kind: SccpVoidKindV1::Frozen,
            first_nonce: 9,
            count: 1,
            message_id_or_zero: [0; 32],
        },
    )
    .unwrap();
    attest(&mut stx, &attest_action(SccpDeploymentProgressV1::Frozen)).unwrap();
    assert_eq!(
        store::routes::get(&*stx.world, &NETWORK).unwrap().revisions[&1].quarantine,
        original
    );
    assert!(
        quarantine(
            &mut stx,
            SccpRouteRevisionActionV1 {
                revision: 99,
                ..target
            },
            ControlCauseV1::for_test([5; 32], [6; 32])
        )
        .is_err()
    );
}

#[test]
fn quarantined_retirement_requires_the_single_completed_reconciliation_window() {
    use crate::smartcontracts::isi::sccp::reconciliation;
    use iroha_data_model::sccp::{
        governance::SccpOpenReconciliationActionV1, params::SccpParametersV1,
        registry::SccpRouteActivationV1,
    };
    let state = blank_state();
    crate::runtime::activate_additions_for_testing(&state.world, "iroha.sccp.risk.v1").unwrap();
    let mut block = state.block(header(5));
    let mut stx = block.transaction();
    store::parameters::set(&mut stx, Some(SccpParametersV1::taira_default()));
    let mut route = sample_route(NETWORK);
    route.revisions.get_mut(&1).unwrap().activation = SccpRouteActivationV1::InboundOnly;
    store::routes::insert(&mut stx, NETWORK, route).unwrap();
    let target = SccpRouteRevisionActionV1 {
        network: NETWORK,
        revision: 1,
    };
    let cause = ControlCauseV1::for_test([1; 32], [2; 32]);
    quarantine(&mut stx, target, cause).unwrap();
    let retire = SccpGovernanceProposalV1 {
        network_id: *stx.network_id(),
        base_revisions: vec![],
        actions: vec![SccpGovernanceActionV1::RetireRevision(target)],
    };
    let opening = SccpGovernanceProposalV1 {
        network_id: *stx.network_id(),
        base_revisions: vec![],
        actions: vec![SccpGovernanceActionV1::OpenSccpReconciliation(
            SccpOpenReconciliationActionV1 {
                network: NETWORK,
                revision: 1,
                window_ms: 1,
            },
        )],
    };
    let premature = enact(
        &mut stx,
        cause.certificate_id,
        cause.effect_hash,
        S0,
        &retire,
    );
    assert!(
        premature.is_err(),
        "SCCP quarantined retirement must await reconciliation"
    );
    assert!(
        premature
            .unwrap_err()
            .to_string()
            .contains("reconciled before retirement")
    );
    enact(
        &mut stx,
        cause.certificate_id,
        cause.effect_hash,
        S0,
        &opening,
    )
    .unwrap();
    assert!(!reconciliation::is_reconciled(&*stx.world, NETWORK, 1));
    assert!(
        enact(
            &mut stx,
            cause.certificate_id,
            cause.effect_hash,
            S0,
            &opening
        )
        .is_err()
    );
    assert!(
        enact(
            &mut stx,
            cause.certificate_id,
            cause.effect_hash,
            S0,
            &retire
        )
        .is_err()
    );
    assert!(!reconciliation::end_one(&mut stx, NETWORK, 1).unwrap());
    stx.apply();
    block.commit_world_overlay_for_testing().unwrap();
    let mut block = state.block(header(500_000));
    let mut stx = block.transaction();
    // This directly tests the rank-3 reducer. The production shared pass must acquire
    // its original higher-rank receipt before it can call this reducer.
    reconciliation::tests::close_with_source(&mut stx);
    assert!(reconciliation::is_reconciled(&*stx.world, NETWORK, 1));
    enact(
        &mut stx,
        cause.certificate_id,
        cause.effect_hash,
        S0,
        &retire,
    )
    .unwrap();
    let route = store::routes::get(&*stx.world, &NETWORK).unwrap();
    assert_eq!(
        route.revisions[&1].activation,
        SccpRouteActivationV1::Retired
    );
    assert_eq!(
        route.revisions[&1].quarantine.unwrap().certificate_id,
        [1; 32]
    );
}
