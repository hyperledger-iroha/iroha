//! Governed completion availability, timed restrictions and obligations at the active cut.

use super::*;
use crate::smartcontracts::isi::sccp::{
    reconciliation, reconciliation_store,
    risk::{self, preserves_obligations},
    test_support::{
        ONE_XOR, authority, funded_route_state, header, install_exposure_fixture,
        install_value_route,
    },
};
use crate::state::StateReadOnly as _;
use iroha_data_model::{
    bridge::SccpNetworkV1,
    governance::anonymous_ballot::{
        RegisterParliamentCredentialV1, SubmitAnonymousParliamentTransitionV1,
    },
    isi::governance::{CreateParliamentGovernanceAttemptV1, SubmitParliamentLifecycleTransitionV1},
    isi::sccp::{FundSccpReconciliationV1, RecordSccpMessage},
    runtime::{
        definition::{RestrictionEntryV1, RestrictionV1},
        lifecycle::{ChangeSetV1, RestrictionKindV1, RootScopeV1, SelectionTransitionV1},
    },
    sccp::native::SccpQuarantineV1,
};

const ETH: SccpNetworkV1 = SccpNetworkV1::EthereumMainnet;

fn restricted(
    current: &RootSelectionV1,
    wire: &str,
    implementation: bool,
    restriction: RestrictionV1,
) -> RootSelectionV1 {
    let binding = current.bindings.iter().find(|b| b.wire_id == wire).unwrap();
    let definition = if implementation {
        binding.implementation
    } else {
        binding.interface
    };
    let mut next = current.clone();
    next.restrictions.push(RestrictionEntryV1 {
        definition,
        restriction,
    });
    next.restrictions.sort_unstable();
    next
}

#[test]
fn recovery_execution_honors_the_same_height_as_runtime_dispatch() {
    let state = funded_route_state(&authority(1), ONE_XOR);
    let mut block = state.block(header(9));
    let mut tx = block.transaction();
    let current = tx.world.runtime_selection().clone();
    for implementation in [false, true] {
        for wire in [
            FundSccpReconciliationV1::WIRE_ID,
            ProveSccpRotationV1::WIRE_ID,
        ] {
            for restriction in [
                RestrictionV1::AdmissionClosed(10),
                RestrictionV1::CompletionOnly(10),
                RestrictionV1::Disabled(10),
                RestrictionV1::Deprecated(10),
            ] {
                let next = restricted(&current, wire, implementation, restriction);
                let runs = matches!(restriction, RestrictionV1::Deprecated(_));
                assert!(risk::require_recovery_wire(&next, wire, 9).is_ok());
                assert_eq!(risk::require_recovery_wire(&next, wire, 10).is_ok(), runs);
                assert_eq!(risk::require_recovery_wire(&next, wire, 11).is_ok(), runs);
                *tx.world.runtime_selection.get_mut() = next;
                risk::require_funding_selected(&tx).unwrap();
                risk::require_rotation_selected(&tx).unwrap();
            }
        }
    }
}

#[test]
fn a_live_route_preserves_every_completion_root_but_not_new_work() {
    let state = funded_route_state(&authority(1), ONE_XOR);
    let mut block = state.block(header(4));
    let mut tx = block.transaction();
    install_value_route(&mut tx, ETH, 1, SccpRouteActivationV1::InboundOnly, ONE_XOR);
    let current = tx.world.runtime_selection();
    assert!(!parliament_anonymous_installed(current).unwrap());
    assert!(permits_exposure(&*tx.world));
    for wire in [
        wire_id_of::<Keepalive>(),
        wire_id_of::<ProposeSccpRouteGovernance>(),
        wire_id_of::<CreateParliamentGovernanceAttemptV1>(),
        wire_id_of::<SubmitParliamentLifecycleTransitionV1>(),
        wire_id_of::<SettleSccpV1>(),
        wire_id_of::<AdvanceSccpLightClientV1>(),
        wire_id_of::<ReportSccpLightClientEquivocationV1>(),
        wire_id_of::<SubmitSccpForgeryEvidenceV1>(),
        wire_id_of::<ProveSccpForgedMintV1>(),
        wire_id_of::<SubmitSccpInboundMessageV1>(),
        wire_id_of::<SubmitSccpOutboundVoidV1>(),
        wire_id_of::<ProveSccpRotationV1>(),
    ] {
        let wire = wire.unwrap();
        let mut unbound = current.clone();
        unbound.bindings.retain(|b| b.wire_id != wire);
        assert!(!preserves_obligations(&*tx.world, &unbound), "{wire}");
        for implementation in [false, true] {
            for restriction in [
                RestrictionV1::Disabled(1),
                RestrictionV1::AdmissionClosed(5),
                RestrictionV1::CompletionOnly(u64::MAX),
                RestrictionV1::Deprecated(1),
            ] {
                let next = restricted(current, wire, implementation, restriction);
                assert_eq!(
                    preserves_obligations(&*tx.world, &next),
                    matches!(restriction, RestrictionV1::Deprecated(_)),
                    "{wire} {implementation} {restriction:?}",
                );
            }
        }
    }
    for wire in [
        wire_id_of::<RecordSccpMessage>().unwrap(),
        FundSccpReconciliationV1::WIRE_ID,
    ] {
        let next = restricted(current, wire, false, RestrictionV1::AdmissionClosed(5));
        assert!(preserves_obligations(&*tx.world, &next));
    }
}

#[test]
fn anonymous_activation_replaces_timed_admission_and_the_genesis_operator_needs_no_ballot() {
    use crate::runtime::{
        activate_additions_for_testing, catalog::additions::PARLIAMENT_ANONYMOUS,
    };
    use iroha_data_model::parameter::Parameter;

    let state = funded_route_state(&authority(1), ONE_XOR);
    activate_additions_for_testing(&state.world, PARLIAMENT_ANONYMOUS.module).unwrap();
    let mut block = state.block(header(4));
    let mut tx = block.transaction();
    install_value_route(&mut tx, ETH, 1, SccpRouteActivationV1::InboundOnly, ONE_XOR);
    let current = tx.world.runtime_selection().clone();
    assert!(parliament_anonymous_installed(&current).unwrap());
    for wire in parliament_runtime_enactment::TIMED_OVN_ADMISSION_WIRE_IDS {
        assert!(!executable(&current, wire, u64::MAX));
    }
    assert!(permits_exposure(&*tx.world));
    let closed = |wire| restricted(&current, wire, false, RestrictionV1::AdmissionClosed(42));
    for wire in [
        CreateAnonymousParliamentAttemptV1::WIRE_ID,
        SubmitAnonymousParliamentTransitionV1::WIRE_ID,
        RegisterParliamentCredentialV1::WIRE_ID,
    ] {
        assert!(!preserves_obligations(&*tx.world, &closed(wire)), "{wire}");
        let deprecated = restricted(&current, wire, false, RestrictionV1::Deprecated(1));
        assert!(preserves_obligations(&*tx.world, &deprecated), "{wire}");
    }
    let operator = authority(1);
    tx.world
        .set_parameter_for_testing(Parameter::Custom(
            sccp_operator::custom_parameter(&operator).unwrap(),
        ))
        .unwrap();
    assert!(
        crate::smartcontracts::isi::sccp::governance::is_test_network_operator(&tx, &operator)
            .unwrap()
    );
    assert!(preserves_obligations(
        &*tx.world,
        &closed(CreateAnonymousParliamentAttemptV1::WIRE_ID)
    ));
    assert!(!preserves_obligations(
        &*tx.world,
        &closed(wire_id_of::<ProposeSccpRouteGovernance>().unwrap())
    ));
    assert!(!preserves_obligations(
        &*tx.world,
        &closed(wire_id_of::<Keepalive>().unwrap())
    ));
}

#[test]
fn a_valid_change_set_can_contain_unexposed_staging_but_cannot_strand_new_exposure() {
    let state = funded_route_state(&authority(1), ONE_XOR);
    let mut block = state.block(header(4));
    let mut tx = block.transaction();
    install_value_route(&mut tx, ETH, 1, SccpRouteActivationV1::Staged, ONE_XOR);
    install_exposure_fixture(&mut tx, ETH);
    let current = tx.world.runtime_selection();
    let wire = wire_id_of::<SettleSccpV1>().unwrap();
    let kind = RestrictionKindV1::Disabled;
    let next = restricted(current, wire, false, kind.at(5));
    let change = ChangeSetV1 {
        network: *tx.network_id(),
        root: RootScopeV1::Universal,
        predecessor: current.id().unwrap(),
        successor: next.id().unwrap(),
        effective_height: 5,
        publish: Vec::new(),
        transitions: vec![SelectionTransitionV1::Restrict {
            definition: current
                .bindings
                .iter()
                .find(|b| b.wire_id == wire)
                .unwrap()
                .interface,
            restriction: kind,
        }],
        qualification: [9; 32],
    };
    let next = change
        .apply(
            current,
            &crate::runtime::release_catalog().unwrap().definitions,
        )
        .unwrap()
        .selection;
    assert!(preserves_obligations(&*tx.world, &next));
    risk::check_new_exposure(&mut tx, ETH, 1, 0).unwrap();
    *tx.world.runtime_selection.get_mut() = next;
    let error = risk::check_new_exposure(&mut tx, ETH, 1, 0).unwrap_err();
    assert!(
        error.to_string().contains("completion instructions"),
        "{error}"
    );
}

#[test]
fn retained_obligations_pin_only_the_paths_they_need() {
    let state = funded_route_state(&authority(1), ONE_XOR);
    let mut block = state.block(header(4));
    let mut tx = block.transaction();
    install_value_route(&mut tx, ETH, 1, SccpRouteActivationV1::Retired, ONE_XOR);
    let current = tx.world.runtime_selection().clone();
    let denied = |wire| restricted(&current, wire, false, RestrictionV1::Disabled(1));
    let baseline = &crate::runtime::release_catalog().unwrap().baseline;
    let key = (ETH, 1);
    assert!(preserves_obligations(&*tx.world, baseline));
    let mut route = store::routes::get(&*tx.world, &ETH).unwrap().clone();
    route.stranded = 3;
    store::routes::insert(&mut tx, ETH, route.clone()).unwrap();
    assert!(!preserves_obligations(&*tx.world, baseline));
    assert!(!preserves_obligations(
        &*tx.world,
        &denied(wire_id_of::<ProposeSccpRouteGovernance>().unwrap())
    ));
    let settlement = denied(wire_id_of::<SettleSccpV1>().unwrap());
    assert!(preserves_obligations(&*tx.world, &settlement));
    for counts in [(0, 1), (1, 0)] {
        store::set_pending_counts(&mut tx, key, counts);
        assert!(!preserves_obligations(&*tx.world, &settlement));
    }
    store::set_pending_counts(&mut tx, key, (0, 0));
    reconciliation_store::add_pending_refund(&mut tx, key, 1).unwrap();
    assert!(!preserves_obligations(&*tx.world, &settlement));
    reconciliation_store::sub_pending_refund(&mut tx, key, 1).unwrap();
    route.stranded = 0;
    route.revisions.get_mut(&1).unwrap().quarantine = Some(SccpQuarantineV1 {
        certificate_id: [1; 32],
        since_height: 1,
    });
    store::routes::insert(&mut tx, ETH, route).unwrap();
    let advance = denied(wire_id_of::<AdvanceSccpLightClientV1>().unwrap());
    *tx.world.runtime_selection.get_mut() = advance.clone();
    let err = reconciliation::open(&mut tx, ETH, 1, 1).unwrap_err();
    assert!(err.to_string().contains("completion instructions"), "{err}");
    assert!(reconciliation_store::get(&*tx.world, &key).is_none());
    assert!(reconciliation_store::earliest_due(&*tx.world, u64::MAX).is_none());
    *tx.world.runtime_selection.get_mut() = current.clone();
    reconciliation::open(&mut tx, ETH, 1, 1).unwrap();
    assert!(!preserves_obligations(&*tx.world, baseline));
    assert!(!preserves_obligations(&*tx.world, &advance));
    assert!(preserves_obligations(
        &*tx.world,
        &denied(ProveSccpRotationV1::WIRE_ID)
    ));
}
