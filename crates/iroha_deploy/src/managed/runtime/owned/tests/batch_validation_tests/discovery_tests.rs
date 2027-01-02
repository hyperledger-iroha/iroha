//! Compare pre-discovery admission and per-turn policy reads with the original serial paths.

use super::*;
use crate::{
    localnet::service_authorities::{count_profile_images, count_profile_validations},
    managed::{
        runtime::renewal::renewal_policies,
        service_authority::{ServiceChildInventory, profile_validation_test_support},
        service_bootstrap::ManagedServiceBootstrap,
        service_policies::GeneratedServicePolicies,
    },
};

fn limits(allocated: usize) -> norito::DecodeLimits {
    let finite = 64 * 1024 * 1024;
    norito::DecodeLimits::new(finite, finite, finite, allocated, 64)
}

#[test]
fn renewal_policy_read_reuses_the_image_but_reopens_the_original_bootstrap() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let prepared = &fixture.prepared;
    let turn = budget();
    turn.progress.enter(Phase::CustodyRenewal);
    let old = || turn.call(|_| ManagedServiceBootstrap::open(prepared)?.selected_policies());
    let wire = |policies: std::result::Result<GeneratedServicePolicies, Failure>| {
        policies.map(|policies| norito::encode_canonical(&policies).unwrap())
    };
    let (expected, captures) = count_profile_validations(old);
    let expected = wire(expected).unwrap();
    assert_eq!(captures, 1);
    for gateway in &fixture.gateways {
        let ((policies, opens), captures) = count_profile_validations(|| {
            ServiceChildInventory::test_count_authority_opens(|| {
                renewal_policies(prepared, &turn, gateway)
            })
        });
        assert_eq!((captures, opens), (0, 1));
        assert_eq!(wire(policies).unwrap(), expected);
    }

    // Each call releases Bootstrap. A busy or missing original must not hit a warm result.
    let read = || renewal_policies(prepared, &turn, &fixture.gateways[0]);
    let busy = ManagedServiceBootstrap::open(prepared).unwrap();
    assert_eq!(read().err(), Some(turn.progress.unconfirmed()));
    drop(busy);
    let purpose = prepared
        .context
        .client_config
        .parent()
        .unwrap()
        .join("runtime/service-operations/network/service-bootstrap");
    let saved = purpose.with_file_name("saved-bootstrap");
    std::fs::rename(&purpose, &saved).unwrap();
    assert!(read().is_err());
    assert!(!purpose.exists());
    std::fs::rename(saved, purpose).unwrap();
    assert_eq!(wire(read()).unwrap(), expected);

    let baseline = DecodeBudgetContext::new(limits(64 << 20));
    assert_eq!(wire(baseline.with(old)).unwrap(), expected);
    let charge = usize::try_from(baseline.consumed_allocated_bytes()).unwrap();
    assert!(charge > 1);
    for allocated in [1, charge - 1, charge] {
        let before = DecodeBudgetContext::new(limits(allocated));
        let after = DecodeBudgetContext::new(limits(allocated));
        let (original, old_captures) = count_profile_validations(|| before.with(old));
        let (actual, captures) = count_profile_validations(|| after.with(read));
        assert_eq!(wire(actual), wire(original));
        assert_eq!(captures, old_captures);
        assert_eq!(
            after.consumed_allocated_bytes(),
            before.consumed_allocated_bytes()
        );
    }

    // Cancellation during a busy original's ordinary refusal takes precedence.
    let busy = ManagedServiceBootstrap::open(prepared).unwrap();
    let cancelled = Arc::clone(&turn.cancelled);
    let _hook = profile_validation_test_support::on_existing_child_exit(move |result| {
        assert!(result.is_err());
        cancelled.store(true, Ordering::Release);
    });
    assert_eq!(read().err(), Some(turn.progress.cancelled()));
    drop(busy);
    let (cancelled, opens) = ServiceChildInventory::test_count_authority_opens(read);
    assert_eq!(cancelled.err(), Some(turn.progress.cancelled()));
    assert_eq!(opens, 0);
    fixture.processes.stop().unwrap();
}

fn discovery(
    fixture: &mut Fixture,
    budget: &activation::Budget,
) -> std::result::Result<[RetainedProviderServicePlan; 3], Failure> {
    activation::discovery_provider_plans(&fixture.prepared, &mut fixture.gateways, budget)
}

#[test]
fn discovery_plans_return_the_original_slots_after_both_launch_checks() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let expected = fixture.prepared.provider_service_plans().unwrap().unwrap();
    let turn = budget();
    turn.progress.enter(Phase::DiscoveryPreparation);
    let (prior, serial) = trace(|| original(&mut fixture, &turn));
    prior.unwrap();
    let (direct, direct_images) = count_profile_images(|| grouped(&mut fixture, &turn));
    direct.unwrap();
    let ((result, shared), discovery_images) =
        count_profile_images(|| trace(|| discovery(&mut fixture, &turn)));
    assert_eq!(discovery_images, direct_images, "no second plan selection");
    for (actual, expected) in result.unwrap().iter().zip(&expected) {
        assert_eq!(actual.provider_id(), expected.provider_id());
        assert_eq!(actual.network_id(), expected.network_id());
        assert_eq!(actual.slot(), expected.slot());
        assert_eq!(
            actual.original_profile_commitment(),
            expected.original_profile_commitment()
        );
        assert_eq!(actual.admission_material(), expected.admission_material());
        assert_eq!(actual.reserve_terms(), expected.reserve_terms());
        assert_eq!(actual.pricing(), expected.pricing());
        assert_eq!(actual.declaration(), expected.declaration());
        assert_eq!(actual.https_origin(), expected.https_origin());
    }
    assert_eq!((serial.revisions, shared.revisions), (3, 2));
    assert_eq!(shared.exit_material, Some(true));
    assert_eq!(shared.scoped_revisions, 0);
    assert_eq!(shared.providers, [0, 1, 2]);
    assert_eq!(&shared.running[..6], serial.running.as_slice());
    assert_eq!(
        shared.running[6..],
        fixture.gateways.each_ref().map(OwnedGateway::provider)
    );

    fixture.gateways.swap(0, 1);
    let (result, refused) = trace(|| discovery(&mut fixture, &turn));
    assert_eq!(result.err(), Some(turn.progress.unconfirmed()));
    assert_eq!(refused.exit_material, Some(true));
    assert!(refused.providers.is_empty());
    fixture.gateways.swap(0, 1);
    fixture.processes.stop().unwrap();
    assert!(discovery(&mut fixture, &turn).is_err());
}

#[test]
fn discovery_plans_close_changed_material_and_children_even_when_cancelled() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let path = fixture.gateways[0]
        .launch
        .revision
        .peer(1)
        .unwrap()
        .path()
        .to_owned();
    let bytes = zeroize::Zeroizing::new(std::fs::read(&path).unwrap());
    for cancel in [false, true] {
        let turn = budget();
        turn.progress.enter(Phase::DiscoveryPreparation);
        let cancelled = Arc::clone(&turn.cancelled);
        let selected = path.clone();
        on(At::Provider(0), move || {
            std::fs::write(selected, b"changed after first provider").unwrap();
            cancelled.store(cancel, Ordering::Release);
        });
        let (result, observed) = trace(|| discovery(&mut fixture, &turn));
        assert_eq!(
            result.err(),
            Some(if cancel {
                turn.progress.cancelled()
            } else {
                turn.progress.unconfirmed()
            })
        );
        assert_eq!(observed.revisions, 2);
        assert_eq!(observed.exit_material, Some(false));
        assert_eq!(
            observed.running[observed.running.len() - 3..],
            fixture.gateways.each_ref().map(OwnedGateway::provider)
        );
        std::fs::write(&path, bytes.as_slice()).unwrap();
        discovery(&mut fixture, &budget()).unwrap();
    }
    fixture.processes.stop().unwrap();
}

#[test]
fn discovery_plans_preserve_serial_decode_charges_and_refusals() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let turn = budget();
    turn.progress.enter(Phase::DiscoveryPreparation);
    let baseline = DecodeBudgetContext::new(limits(64 << 20));
    baseline.with(|| original(&mut fixture, &turn)).unwrap();
    let charge = usize::try_from(baseline.consumed_allocated_bytes()).unwrap();
    assert!(charge > 1);
    for allocated in [1, charge - 1, charge] {
        let before = DecodeBudgetContext::new(limits(allocated));
        let after = DecodeBudgetContext::new(limits(allocated));
        let (expected, serial) = trace(|| before.with(|| original(&mut fixture, &turn)));
        let (result, observed) = trace(|| after.with(|| discovery(&mut fixture, &turn)));
        assert_eq!(result.map(drop), expected);
        assert_eq!(observed.revisions, serial.revisions);
        assert_eq!(observed.running, serial.running);
        assert_eq!(observed.exit_material, None);
        assert_eq!(
            after.consumed_allocated_bytes(),
            before.consumed_allocated_bytes()
        );
    }
    let expired = activation::Budget {
        timeout: Duration::ZERO,
        ..turn
    };
    let (result, observed) = trace(|| discovery(&mut fixture, &expired));
    assert_eq!(result.err(), Some(expired.progress.deadline()));
    assert_eq!(observed.revisions, 0);
    assert!(observed.running.is_empty());
    fixture.processes.stop().unwrap();
}

#[test]
fn discovery_and_renewal_keep_the_standalone_path_for_an_owned_renderer() {
    let _resources = crate::managed::native_test_guard();
    let Fixture {
        mut processes,
        gateways,
        prepared,
        _temporary,
    } = fixture();
    drop(gateways);
    let launch = Arc::try_unwrap(processes.launch.take().unwrap())
        .ok()
        .expect("sole test launch");
    drop(launch.owner);
    let revision = Arc::try_unwrap(launch.revision)
        .ok()
        .expect("sole test revision");
    let construction = DecodeBudgetContext::new(limits(64 << 20));
    let owner = construction
        .with(|| GeneratedServiceRuntime::open(&prepared))
        .unwrap();
    processes.launch = Some(GeneratedLaunch::new(Arc::new(owner), revision, &prepared).unwrap());
    let mut gateways = processes.gateways().unwrap();
    assert!(!norito::core::decode_limits_active());
    assert!(gateways[0].read_renderer().is_none());

    let (plans, observed) =
        trace(|| activation::discovery_provider_plans(&prepared, &mut gateways, &budget()));
    plans.unwrap();
    assert_eq!(observed.revisions, 3);
    assert_eq!(observed.running.len(), 6);
    assert_eq!(observed.exit_material, None);
    let (selected, captures) =
        count_profile_validations(|| renewal_policies(&prepared, &budget(), &gateways[0]));
    selected.unwrap();
    assert_eq!(captures, 1);
    processes.stop().unwrap();
}
