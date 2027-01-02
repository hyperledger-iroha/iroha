//! Genuine catalog revisions and directly owned children exercise the callback-free round.
//! Child handles exercise the original process ownership and liveness checks.

use super::*;
use crate::managed::runtime::progress::{Cause, Failure, Phase, Progress};
use iroha_fs::{PrivateDirectory, PublishMode};
use norito::core::DecodeBudgetContext;
use std::cell::RefCell;

mod discovery_tests;

#[derive(Default, Debug)]
struct Trace {
    revisions: usize,
    scoped_revisions: usize,
    running: Vec<ProviderId>,
    providers: Vec<usize>,
    exit_material: Option<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum At {
    Entry,
    Provider(usize),
    Binding(usize),
    ThirdCatalogBindingRefused,
    Running(ProviderId),
}

type Hook = (At, Box<dyn FnOnce()>);
thread_local! {
    static TRACE: RefCell<Option<Trace>> = const { RefCell::new(None) };
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        TRACE.with(|value| {
            let _ = value.borrow_mut().take();
        });
        HOOK.with(|value| {
            let _ = value.borrow_mut().take();
        });
    }
}

fn trace<T>(action: impl FnOnce() -> T) -> (T, Trace) {
    TRACE.with(|value| assert!(value.borrow_mut().replace(Trace::default()).is_none()));
    let _restore = Restore;
    let result = action();
    (
        result,
        TRACE.with(|value| value.borrow_mut().take().unwrap()),
    )
}

fn on(at: At, action: impl FnOnce() + 'static) {
    HOOK.with(|value| assert!(value.borrow_mut().replace((at, Box::new(action))).is_none()));
}

fn after(at: At) {
    let action = HOOK.with(|value| {
        let mut value = value.borrow_mut();
        if value.as_ref().is_some_and(|(selected, _)| *selected == at) {
            value.take().map(|(_, action)| action)
        } else {
            None
        }
    });
    if let Some(action) = action {
        action();
    }
}

pub(in crate::managed::runtime::owned) fn revision(scoped: bool) {
    TRACE.with(|value| {
        if let Some(value) = value.borrow_mut().as_mut() {
            value.revisions += 1;
            value.scoped_revisions += usize::from(scoped);
        }
    });
}

pub(in crate::managed::runtime::owned) fn running(provider: ProviderId) {
    TRACE.with(|value| {
        if let Some(value) = value.borrow_mut().as_mut() {
            value.running.push(provider);
        }
    });
    after(At::Running(provider));
}

pub(in crate::managed::runtime::owned) fn after_entry() {
    after(At::Entry);
}

pub(in crate::managed::runtime::owned) fn before_binding(index: usize) {
    after(At::Binding(index));
}

impl GeneratedServiceRuntime {
    pub(in crate::managed) fn before_catalog_binding_exit_for_test(checked: &[Result<()>; 3]) {
        if matches!(
            checked,
            [Ok(()), Ok(()), Err(crate::managed::Error::Invalid(message))]
                if message == "the observed gateway compliance binding differs"
        ) {
            after(At::ThirdCatalogBindingRefused);
        }
    }
}

pub(in crate::managed::runtime::owned) fn after_provider(index: usize) {
    TRACE.with(|value| {
        if let Some(value) = value.borrow_mut().as_mut() {
            value.providers.push(index);
        }
    });
    after(At::Provider(index));
}

pub(in crate::managed::runtime::owned) fn exit_material(result: &Result<()>) {
    TRACE.with(|value| {
        if let Some(value) = value.borrow_mut().as_mut() {
            value.exit_material = Some(result.is_ok());
        }
    });
}

struct Fixture {
    processes: PeerProcesses,
    gateways: [OwnedGateway; 3],
    prepared: PreparedLocalnet,
    _temporary: tempfile::TempDir,
}

fn fixture() -> Fixture {
    let (temporary, prepared, launch) = super::launch();
    let mut processes = PeerProcesses::with_background(Arc::new(AtomicBool::new(false)));
    processes.launch = Some(launch);
    for _ in 0..4 {
        processes.children.push(Arc::new(Mutex::new(
            // The fixture owns the input pipe until EOF or explicit process cleanup.
            // Each validation receives its own original budget.
            Command::new("/bin/cat")
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        )));
    }
    let gateways = processes.gateways().unwrap();
    Fixture {
        processes,
        gateways,
        prepared,
        _temporary: temporary,
    }
}

fn budget() -> activation::Budget {
    activation::Budget {
        started: Instant::now(),
        timeout: Duration::from_secs(120),
        startup_deadline_ns: None,
        utc_ceiling_unix_ms: None,
        cancelled: Arc::new(AtomicBool::new(false)),
        progress: Arc::new(Progress::default()),
    }
}

#[test]
fn acquire_gateway_handles_from_one_revision_preserves_each_child_and_closes_material() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let providers = fixture.gateways.each_ref().map(OwnedGateway::provider);
    let original_at = Instant::now();
    let (original, individual) = trace(|| original_handles(&fixture.processes));
    original.unwrap();
    let original_elapsed = original_at.elapsed();
    let shared_at = Instant::now();
    let (result, observed) = trace(|| fixture.processes.gateways());
    let acquired = result.unwrap();
    eprintln!(
        "direct gateway handles: individual={original_elapsed:?}, shared={:?}",
        shared_at.elapsed()
    );
    assert_eq!(individual.revisions, 3);
    assert_eq!(observed.revisions, 2);
    assert_eq!(observed.running, [providers, providers].concat());
    for (prior, current) in fixture.gateways.iter().zip(acquired) {
        assert_eq!(prior.provider(), current.provider());
        assert!(Arc::ptr_eq(&prior.child, &current.child));
        assert!(Arc::ptr_eq(&prior.launch, &current.launch));
    }

    let path = fixture.gateways[0]
        .launch
        .revision
        .peer(1)
        .unwrap()
        .path()
        .to_owned();
    let bytes = std::fs::read(&path).unwrap();
    on(At::Running(providers[0]), move || {
        let mut changed = bytes;
        changed.extend_from_slice(b"\n# changed between original child selections\n");
        std::fs::write(path, changed).unwrap();
    });
    let (result, changed) = trace(|| fixture.processes.gateways());
    assert!(result.is_err());
    assert_eq!(changed.revisions, 2);
    fixture.processes.stop().unwrap();
}

#[test]
fn deferred_gateway_selection_checks_the_original_launch_at_use() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let (selection, captured) = trace(|| fixture.processes.defer_gateways());
    assert_eq!(captured.revisions, 0);
    assert!(captured.running.is_empty());
    let (acquired, validated) = trace(|| selection.unwrap().open());
    assert_eq!(validated.revisions, 2);
    for (original, current) in fixture.gateways.iter().zip(acquired.unwrap()) {
        assert_eq!(original.provider(), current.provider());
        assert!(Arc::ptr_eq(&original.child, &current.child));
        assert!(Arc::ptr_eq(&original.launch, &current.launch));
    }
    let pending = fixture.processes.defer_gateways().unwrap();
    fixture.processes.stop().unwrap();
    assert!(pending.open().is_err());
    assert!(fixture.processes.defer_gateways().is_err());
}

#[test]
fn background_gateway_selection_keeps_status_responsive_and_refuses_changed_material() {
    const CONTROL_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let _resources = crate::managed::native_test_guard();
    let Fixture {
        mut processes,
        gateways,
        _temporary: temporary,
        ..
    } = fixture();
    let cancelled = Arc::clone(&processes.background.as_ref().unwrap().cancelled);
    let deferred = processes.defer_gateways().unwrap();
    let directory = PrivateDirectory::open_or_create(temporary.path().join("control")).unwrap();
    let listener = transport::Listener::bind(&directory).unwrap();
    let (entered, entered_rx) = mpsc::sync_channel(1);
    let (release, release_rx) = mpsc::sync_channel(1);
    let (result, result_rx) = mpsc::sync_channel(1);
    processes
        .spawn_refresh(move || {
            // Hold the actual background validation path until the listener has replied.
            // The full native launch/plan validation still runs after this scheduling gate.
            entered.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(20)).unwrap();
            result.send(deferred.open().map(|_| ())).unwrap();
        })
        .unwrap();
    entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    let client_directory = PrivateDirectory::open_exact(directory.path()).unwrap();
    let client = thread::spawn(move || {
        transport::request_as_until::<ControlRequest>(
            &client_directory,
            &ControlRequest {
                token: CONTROL_TOKEN.to_owned(),
                action: ControlAction::Status,
            },
            Instant::now() + Duration::from_secs(10),
        )
    });
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut connection = loop {
        if let Some(connection) = listener.accept().unwrap() {
            break connection;
        }
        assert!(
            Instant::now() < deadline,
            "status must not wait for gateway validation"
        );
        thread::sleep(Duration::from_millis(1));
    };
    let request = connection.receive().unwrap();
    assert!(same_token(&request.token, CONTROL_TOKEN));
    assert_eq!(request.action, ControlAction::Status);
    connection.reply(&request).unwrap();
    assert_eq!(
        client.join().unwrap().unwrap().action,
        ControlAction::Status
    );
    assert!(matches!(
        result_rx.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));

    let path = gateways[0].launch.revision.peer(0).unwrap().path();
    let original = std::fs::read(path).unwrap();
    let mut changed = original.clone();
    changed.extend_from_slice(b"\n# invalid before background validation\n");
    std::fs::write(path, changed).unwrap();
    release.send(()).unwrap();
    assert!(
        result_rx
            .recv_timeout(Duration::from_secs(20))
            .unwrap()
            .is_err()
    );
    std::fs::write(path, original).unwrap();
    cancelled.store(true, Ordering::Release);
    processes.stop().unwrap();
}

fn original_handles(processes: &PeerProcesses) -> Result<[OwnedGateway; 3]> {
    let launch = processes.launch.as_ref().unwrap();
    let [a, b, c] = launch
        .owner
        .original_provider_plans(&launch.original)?
        .unwrap();
    Ok([
        processes.gateway(a.provider_id())?,
        processes.gateway(b.provider_id())?,
        processes.gateway(c.provider_id())?,
    ])
}

#[test]
fn acquire_gateway_handles_preserves_active_decode_allocation_and_stopped_child_refusal() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let processes = &fixture.processes;
    let original = || original_handles(processes);
    let finite = 64 * 1024 * 1024;
    let limits = |alloc| norito::DecodeLimits::new(finite, finite, finite, alloc, 64);
    let baseline = DecodeBudgetContext::new(limits(finite));
    baseline.with(original).unwrap();
    let charge = usize::try_from(baseline.consumed_allocated_bytes()).unwrap();
    assert!(charge > 1);
    for allocated in [1, charge - 1, charge] {
        let before = DecodeBudgetContext::new(limits(allocated));
        let after = DecodeBudgetContext::new(limits(allocated));
        let describe = |result: Result<[OwnedGateway; 3]>| {
            result
                .map(|handles| handles.each_ref().map(OwnedGateway::provider))
                .map_err(|error| error.to_string())
        };
        let (expected, old_trace) = trace(|| describe(before.with(original)));
        let (actual, new_trace) = trace(|| describe(after.with(|| processes.gateways())));
        assert_eq!(actual, expected);
        assert_eq!(new_trace.revisions, old_trace.revisions);
        assert_eq!(new_trace.running, old_trace.running);
        assert_eq!(
            after.consumed_allocated_bytes(),
            before.consumed_allocated_bytes()
        );
    }
    {
        let mut child = fixture.processes.children[1].lock().unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
    }
    assert!(fixture.processes.gateways().is_err());
    fixture.processes.stop().unwrap();
}

// Literal pre-grouping recipe, including each independent Budget::call and final check.
fn original(
    fixture: &mut Fixture,
    budget: &activation::Budget,
) -> std::result::Result<(), Failure> {
    let plans = budget.call(|_| {
        fixture.gateways[0]
            .original_provider_plans(&fixture.prepared)?
            .ok_or_else(|| invalid("original provider plans absent"))
    })?;
    for (plan, gateway) in plans.iter().zip(&mut fixture.gateways) {
        if plan.provider_id() != gateway.provider() {
            return Err(budget.progress.unconfirmed());
        }
        activation::validate_live(&fixture.prepared, gateway, budget)?;
    }
    budget.check()?;
    Ok(())
}

fn grouped(fixture: &mut Fixture, budget: &activation::Budget) -> std::result::Result<(), Failure> {
    activation::validate_gateways(&fixture.prepared, &mut fixture.gateways, budget)
}

#[test]
fn gateway_round_validates_one_exact_launch_with_all_original_provider_checks() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let providers = fixture.gateways.each_ref().map(|gateway| gateway.provider);
    let (old, old_trace) = trace(|| original(&mut fixture, &budget()));
    old.unwrap();
    assert_eq!(old_trace.revisions, 3);
    assert_eq!(old_trace.running.len(), 6);
    let (result, observed) = trace(|| grouped(&mut fixture, &budget()));
    result.unwrap();
    assert_eq!(
        observed.revisions, 2,
        "full aggregate entry and full aggregate exit"
    );
    assert_eq!(observed.scoped_revisions, 2);
    assert_eq!(observed.providers, [0, 1, 2]);
    assert_eq!(observed.exit_material, Some(true));
    assert_eq!(
        observed.running,
        [
            providers[0],
            providers[0],
            providers[1],
            providers[1],
            providers[2],
            providers[2],
            providers[0],
            providers[1],
            providers[2]
        ]
    );
    fixture.processes.stop().unwrap();
}

#[test]
fn gateway_round_refuses_mixed_launch_order_foreign_generation_and_stopped_children() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let original_launch = Arc::clone(&fixture.gateways[1].launch);
    fixture.gateways[1].launch = Arc::new(GeneratedLaunch {
        owner: Arc::clone(&original_launch.owner),
        revision: Arc::clone(&original_launch.revision),
        original: original_launch.original.clone(),
        active: AtomicBool::new(true),
    });
    let (result, observed) = trace(|| grouped(&mut fixture, &budget()));
    assert!(
        result.is_err(),
        "equal material cannot substitute another launch owner"
    );
    assert_eq!(observed.revisions, 0);
    fixture.gateways[1].launch = original_launch;
    fixture.gateways.swap(0, 1);
    let (result, observed) = trace(|| grouped(&mut fixture, &budget()));
    assert!(result.is_err());
    assert_eq!(observed.revisions, 2);
    assert_eq!(
        observed.running.len(),
        3,
        "ordinary order error still closes every child"
    );
    fixture.gateways.swap(0, 1);
    let mut foreign = fixture.prepared.clone();
    foreign.context.name.push_str("-foreign");
    assert!(activation::validate_gateways(&foreign, &mut fixture.gateways, &budget()).is_err());
    grouped(&mut fixture, &budget()).unwrap();
    let original_child = Arc::clone(&fixture.gateways[1].child);
    let mut exited = Command::new("/usr/bin/true").spawn().unwrap();
    exited.wait().unwrap();
    fixture.gateways[1].child = Arc::new(Mutex::new(exited));
    let (result, observed) = trace(|| grouped(&mut fixture, &budget()));
    assert!(
        result.is_err(),
        "an exited original handle cannot pass a shared launch check"
    );
    assert_eq!(observed.revisions, 2);
    assert_eq!(
        observed.running.len(),
        6,
        "two first-provider checks, refused second child, then all exit children"
    );
    fixture.gateways[1].child = original_child;
    fixture.processes.stop().unwrap();
    assert!(fixture.processes.children.is_empty());
    assert!(grouped(&mut fixture, &budget()).is_err());
    assert!(!fixture.gateways[0].launch.active.load(Ordering::Acquire));
}

#[test]
fn activation_imports_cannot_hide_a_changed_revision_between_entry_and_exit() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let path = fixture.gateways[0]
        .launch
        .revision
        .peer(3)
        .unwrap()
        .path()
        .to_owned();
    let original = std::fs::read(&path).unwrap();
    let changed = path.clone();
    on(At::Entry, move || {
        std::fs::write(changed, b"changed activation revision").unwrap();
    });
    let (result, checks) = trace(|| grouped(&mut fixture, &budget()));
    assert!(result.is_err());
    assert_eq!((checks.revisions, checks.scoped_revisions), (2, 2));
    assert_eq!(checks.exit_material, Some(false));
    assert_eq!(checks.running.len(), 9);
    std::fs::write(path, original).unwrap();
    let (result, checks) = trace(|| grouped(&mut fixture, &budget()));
    result.unwrap();
    assert_eq!((checks.revisions, checks.scoped_revisions), (2, 2));
    assert_eq!(checks.exit_material, Some(true));
    fixture.processes.stop().unwrap();
}

#[test]
fn gateway_round_closes_profile_and_children_after_ordinary_error_or_cancellation() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let generation =
        PrivateDirectory::open_exact(fixture.prepared.context.client_config.parent().unwrap())
            .unwrap();
    let original = generation.read("peer3.toml", 1024 * 1024).unwrap();
    let path = generation.path().to_path_buf();
    let selected = fixture.gateways[1].provider;
    fixture.gateways[1].provider = ProviderId::new([0xAC; 32]);
    on(At::Provider(0), move || {
        let root = PrivateDirectory::open_exact(path).unwrap();
        let mut bytes = root.read("peer3.toml", 1024 * 1024).unwrap().to_vec();
        bytes.extend_from_slice(b"\n# changed original gateway round profile\n");
        root.write_atomic("peer3.toml", &bytes, PublishMode::Replace)
            .unwrap();
    });
    let (result, observed) = trace(|| grouped(&mut fixture, &budget()));
    assert!(result.is_err());
    assert_eq!(observed.providers, [0]);
    assert_eq!(observed.revisions, 2);
    assert_eq!(
        observed.exit_material,
        Some(false),
        "full exit sees persistent mutation despite earlier provider-order error"
    );
    assert_eq!(
        observed.running.len(),
        5,
        "two first-provider checks plus all three exit observations"
    );
    generation
        .write_atomic("peer3.toml", &original, PublishMode::Replace)
        .unwrap();
    fixture.gateways[1].provider = selected;
    grouped(&mut fixture, &budget()).unwrap();

    let cancelled_budget = budget();
    let cancelled = Arc::clone(&cancelled_budget.cancelled);
    on(At::Entry, move || cancelled.store(true, Ordering::Release));
    let (result, observed) = trace(|| grouped(&mut fixture, &cancelled_budget));
    assert!(matches!(
        result,
        Err(Failure::Activation {
            cause: Cause::Cancelled,
            ..
        })
    ));
    assert_eq!(
        observed.revisions, 2,
        "cancellation cannot skip the full admitted source exit"
    );
    assert_eq!(observed.exit_material, Some(true));
    assert_eq!(observed.running.len(), 3);
    fixture.processes.stop().unwrap();
}

#[test]
fn gateway_round_keeps_original_active_decode_admission_and_error_recipe() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let limits = |allocated| {
        let finite = 64 * 1024 * 1024;
        norito::DecodeLimits::new(finite, finite, finite, allocated, 64)
    };
    let baseline = DecodeBudgetContext::new(limits(64 * 1024 * 1024));
    baseline.with(|| original(&mut fixture, &budget())).unwrap();
    let charge = usize::try_from(baseline.consumed_allocated_bytes()).unwrap();
    assert!(charge > 1);
    for allocated in [1, charge - 1, charge] {
        let old = DecodeBudgetContext::new(limits(allocated));
        let (expected, expected_trace) = trace(|| old.with(|| original(&mut fixture, &budget())));
        let current = DecodeBudgetContext::new(limits(allocated));
        let (actual, actual_trace) = trace(|| current.with(|| grouped(&mut fixture, &budget())));
        assert_eq!(actual, expected);
        assert_eq!(actual_trace.revisions, expected_trace.revisions);
        assert_eq!(actual_trace.running, expected_trace.running);
        assert_eq!(actual_trace.scoped_revisions, 0);
        assert_eq!(
            actual_trace.exit_material, None,
            "active path never enters grouped admission"
        );
        assert_eq!(
            current.consumed_allocated_bytes(),
            old.consumed_allocated_bytes()
        );
        if allocated == 1 {
            assert!(actual.is_err());
        }
        if allocated == charge {
            assert_eq!(actual, Ok(()));
            assert_eq!(actual_trace.revisions, 3);
        }
    }
    let expired = activation::Budget {
        timeout: Duration::ZERO,
        ..budget()
    };
    let expected = original(&mut fixture, &expired);
    let active = DecodeBudgetContext::new(limits(1));
    assert_eq!(active.with(|| grouped(&mut fixture, &expired)), expected);
    assert!(matches!(
        expected,
        Err(Failure::Activation {
            phase: Phase::Selection,
            cause: Cause::Deadline
        })
    ));
    fixture.processes.stop().unwrap();
}

#[test]
fn gateway_compliance_pair_reduces_images_with_identical_native_and_child_observations() {
    use crate::localnet::service_authorities::count_profile_images;
    use crate::managed::service_authority::profile_validation_test_support::operation_paths;
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let (((expected, old_trace), old_images), old_locks) = operation_paths(|| {
        count_profile_images(|| {
            GeneratedServiceRuntime::test_full_gateway_pair(|| {
                trace(|| grouped(&mut fixture, &budget()))
            })
        })
    });
    expected.unwrap();
    let (((actual, current), images), locks) =
        operation_paths(|| count_profile_images(|| trace(|| grouped(&mut fixture, &budget()))));
    actual.unwrap();
    assert_eq!((old_images, images), (20, 14));
    assert_eq!(
        locks, old_locks,
        "every original native lock observation remains"
    );
    assert_eq!(current.revisions, old_trace.revisions);
    assert_eq!(current.providers, old_trace.providers);
    assert_eq!(current.running, old_trace.running);
    assert_eq!(current.exit_material, old_trace.exit_material);
    assert_eq!(current.revisions, 2);
    assert_eq!(current.running.len(), 9);
    fixture.processes.stop().unwrap();
}

#[test]
fn gateway_compliance_pair_closes_persistent_change_and_ordinary_error_at_full_exit() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let generation =
        PrivateDirectory::open_exact(fixture.prepared.context.client_config.parent().unwrap())
            .unwrap();
    let original = generation.read("peer3.toml", 1024 * 1024).unwrap();
    let mut changed = original.to_vec();
    changed.extend_from_slice(b"\n# changed between the two compliance projections\n");
    let selected = fixture.gateways[1].provider;
    // The first provider's second image sample used to fail before this ordinary order error.
    // The full aggregate source exit must still take precedence when detection moves later.
    fixture.gateways[1].provider = ProviderId::new([0xAC; 32]);
    for full in [true, false] {
        let path = generation.path().to_path_buf();
        let changed = changed.clone();
        on(At::Binding(0), move || {
            PrivateDirectory::open_exact(path)
                .unwrap()
                .write_atomic("peer3.toml", &changed, PublishMode::Replace)
                .unwrap();
        });
        let (result, observed) = trace(|| {
            if full {
                GeneratedServiceRuntime::test_full_gateway_pair(|| grouped(&mut fixture, &budget()))
            } else {
                grouped(&mut fixture, &budget())
            }
        });
        assert!(result.is_err());
        assert_eq!(observed.revisions, 2);
        assert_eq!(observed.exit_material, Some(false));
        assert_eq!(observed.providers, if full { vec![] } else { vec![0] });
        assert_eq!(observed.running.len(), if full { 4 } else { 5 });
        generation
            .write_atomic("peer3.toml", &original, PublishMode::Replace)
            .unwrap();
    }
    fixture.gateways[1].provider = selected;
    grouped(&mut fixture, &budget()).unwrap();
    fixture.processes.stop().unwrap();
}

#[test]
fn catalog_bindings_share_only_the_image_and_close_even_on_a_rejected_slot() {
    use crate::localnet::service_authorities::count_profile_images;
    use crate::managed::service_authority::profile_validation_test_support::operation_paths;

    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let prepared = &fixture.prepared;
    let gateways = &fixture.gateways;
    let owner = gateways[0].read_renderer().unwrap();
    let providers = gateways.each_ref().map(OwnedGateway::provider);
    let plans = gateways.each_ref().map(|gateway| {
        gateway
            .original_gateway_compliance_plan(prepared)
            .unwrap()
            .unwrap()
    });
    // Observe each individual projection on this thread so the test counts the
    // actual native lock paths and full image walks of all three providers.
    let ((original, images), locks) = operation_paths(|| {
        count_profile_images(|| {
            gateways
                .iter()
                .zip(&plans)
                .try_for_each(|(gateway, plan)| gateway.validate_binding(prepared, plan))
        })
    });
    original.unwrap();
    assert_eq!((images, locks.len()), (6, 12));
    let check = |ids, slots: [usize; 3]| {
        let ((result, images), observed) = operation_paths(|| {
            count_profile_images(|| {
                owner.validate_catalog_bindings(prepared, ids, slots.map(|index| &plans[index]))
            })
        });
        // Full entry and exit bracket all three decodes even if the first
        // comparison fails or the last provider cannot be projected.
        assert_eq!(images, 2);
        assert_eq!(observed, locks);
        result
    };
    check(providers, [0, 1, 2]).unwrap();
    for slots in [[1, 0, 2], [0, 1, 0]] {
        assert!(matches!(
            check(providers, slots),
            Err(crate::managed::Error::Invalid(message))
                if message == "the observed gateway compliance binding differs"
        ));
    }
    let mut foreign = providers;
    foreign[2] = ProviderId::new([0xAC; 32]);
    assert!(matches!(
        check(foreign, [0, 1, 2]),
        Err(crate::managed::Error::Invalid(message))
            if message == "retained generated compliance plan differs"
    ));
    check(providers, [0, 1, 2]).unwrap();
    fixture.processes.stop().unwrap();
}

#[test]
fn catalog_bindings_changed_renderer_at_exit_overrides_a_rejected_third_slot() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let prepared = &fixture.prepared;
    let plans = fixture.gateways.each_ref().map(|gateway| {
        gateway
            .original_gateway_compliance_plan(prepared)
            .unwrap()
            .unwrap()
    });
    let generation =
        PrivateDirectory::open_exact(prepared.context.client_config.parent().unwrap()).unwrap();
    let original = generation.read("peer3.toml", 1024 * 1024).unwrap();
    let mut changed = original.to_vec();
    changed.extend_from_slice(b"\n# changed before the catalog image closed\n");
    let path = generation.path().to_path_buf();
    on(At::ThirdCatalogBindingRefused, move || {
        PrivateDirectory::open_exact(path)
            .unwrap()
            .write_atomic("peer3.toml", &changed, PublishMode::Replace)
            .unwrap();
    });
    let (result, observed) = trace(|| {
        OwnedGateway::validate_catalog_read(
            prepared,
            &fixture.gateways,
            [&plans[0], &plans[1], &plans[0]],
            None,
        )
    });
    assert!(matches!(
        result,
        Err(crate::managed::Error::Invalid(message))
            if message == "retained service profile input custody differs"
    ));
    assert_eq!(observed.revisions, 1);
    generation
        .write_atomic("peer3.toml", &original, PublishMode::Replace)
        .unwrap();
    OwnedGateway::validate_catalog_read(prepared, &fixture.gateways, plans.each_ref(), None)
        .unwrap();
    fixture.processes.stop().unwrap();
}

#[test]
fn catalog_bindings_recheck_caller_limits_and_keep_owned_projections_independent() {
    use crate::localnet::service_authorities::count_profile_images;
    use crate::managed::service_authority::profile_validation_test_support::operation_paths;

    let _resources = crate::managed::native_test_guard();
    let (_temporary, prepared, launch) = super::launch();
    let providers = launch.revision.provider_ids();
    let plans = providers.map(|provider| {
        launch
            .owner
            .original_gateway_compliance_plan(&prepared, provider)
            .unwrap()
            .unwrap()
    });
    let check = |owner: &GeneratedServiceRuntime, grouped| {
        let ((result, images), paths) = operation_paths(|| {
            count_profile_images(|| {
                if grouped {
                    owner.validate_catalog_bindings(&prepared, providers, plans.each_ref())
                } else {
                    providers
                        .into_iter()
                        .zip(&plans)
                        .try_for_each(|(provider, plan)| {
                            let expected = owner
                                .original_gateway_compliance_plan(&prepared, provider)?
                                .ok_or_else(|| invalid("original gateway plan absent"))?;
                            GeneratedServiceRuntime::require_gateway_binding(&expected, plan)
                        })
                }
            })
        });
        (result.map_err(|error| error.to_string()), images, paths)
    };
    let finite = 64 * 1024 * 1024;
    let limits = |allocated| norito::DecodeLimits::new(finite, finite, finite, allocated, 64);
    // The same owner was selected before the caller installed its limits.
    assert!(launch.owner.shares_original_for_read());
    for allocated in [0, 1, finite] {
        let run = |grouped| {
            let context = DecodeBudgetContext::new(limits(allocated));
            let result = context.with(|| check(&launch.owner, grouped));
            (result, context.consumed_allocated_bytes())
        };
        let expected = run(false);
        let actual = run(true);
        assert_eq!(actual, expected);
        let ((result, _, _), _) = actual;
        assert_eq!(result.is_ok(), allocated == finite);
    }
    drop(launch);
    let owned = DecodeBudgetContext::new(limits(finite))
        .with(|| GeneratedServiceRuntime::open(&prepared))
        .unwrap();
    assert!(!owned.shares_original_for_read());
    let expected = check(&owned, false);
    assert_eq!(check(&owned, true), expected);
    expected.0.unwrap();
}

#[test]
fn catalog_status_round_checks_three_original_children_and_their_independent_plans() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let plans = fixture.gateways.each_ref().map(|gateway| {
        gateway
            .original_gateway_compliance_plan(&fixture.prepared)
            .unwrap()
            .unwrap()
    });
    assert!(fixture.gateways[0].read_renderer().is_some());
    let renderer = fixture.gateways[0].read_renderer().unwrap();
    let mut foreign = fixture.prepared.clone();
    foreign.context.name.push_str("-foreign");
    let provider = fixture.gateways[0].provider();
    assert!(renderer.open_catalog_reader(&foreign, provider).is_err());
    assert!(renderer.open_observation(&foreign).is_err());
    // An observation cannot create a missing catalog purpose or take another owner's lock.
    assert!(
        renderer
            .open_catalog_reader(&fixture.prepared, provider)
            .is_err()
    );
    let original = crate::managed::gateway_compliance::ManagedGatewayCompliance::open(
        &fixture.prepared,
        provider,
    )
    .unwrap();
    assert!(
        renderer
            .open_catalog_reader(&fixture.prepared, provider)
            .is_err()
    );
    drop(original);
    let catalog = renderer
        .open_catalog_reader(&fixture.prepared, provider)
        .unwrap();
    assert!(
        crate::managed::gateway_compliance::ManagedGatewayCompliance::open(
            &fixture.prepared,
            provider,
        )
        .is_err()
    );
    drop(catalog);
    let cursor = renderer.open_observation(&fixture.prepared).unwrap();
    let identity = cursor.directory.identity().unwrap();
    assert!(renderer.open_observation(&fixture.prepared).is_err());
    drop(cursor);
    let reopened = crate::managed::service_authority::ServiceAuthority::open_network_existing(
        &fixture.prepared,
        crate::managed::service_authority::NetworkPurpose::ServiceObservation,
    )
    .unwrap()
    .unwrap();
    assert_eq!(reopened.directory.identity().unwrap(), identity);
    drop(reopened);
    let check = |f: &Fixture, indices: [usize; 3]| {
        OwnedGateway::validate_catalog_read(
            &f.prepared,
            &f.gateways,
            indices.map(|index| &plans[index]),
            None,
        )
    };
    let (success, accounted) = trace(|| check(&fixture, [0, 1, 2]));
    success.unwrap();
    assert_eq!(accounted.revisions, 1);
    let ids = fixture.gateways.each_ref().map(|gateway| gateway.provider);
    assert_eq!(
        accounted.running,
        [ids[0], ids[1], ids[2], ids[0], ids[1], ids[2]]
    );
    assert!(check(&fixture, [1, 0, 2]).is_err());
    assert!(check(&fixture, [0, 1, 0]).is_err());
    let saved = Arc::clone(&fixture.gateways[0].child);
    fixture.gateways[0].child = Arc::clone(&fixture.gateways[1].child);
    assert!(check(&fixture, [0, 1, 2]).is_err());
    fixture.gateways[0].child = saved;
    fixture.processes.stop().unwrap();
    assert!(check(&fixture, [0, 1, 2]).is_err());
}

#[test]
fn refresh_imports_keep_both_launch_fences_and_all_four_catalog_bindings() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let prepared = &fixture.prepared;
    let selected = fixture.processes.defer_gateways().unwrap();
    let renderer = selected.refresh_renderer();
    assert!(Arc::ptr_eq(&renderer, &fixture.gateways[0].launch.owner));
    let mut reads = renderer.catalog_launch_reads();
    let mut live = {
        let (result, opening) = trace(|| selected.open_with(Some(&mut reads)));
        assert_eq!((opening.revisions, opening.scoped_revisions), (2, 2));
        result.unwrap()
    };
    let plans = live.each_ref().map(|gateway| {
        gateway
            .original_gateway_compliance_plan(prepared)
            .unwrap()
            .unwrap()
    });
    let turn = budget();
    let ((), checks) = trace(|| {
        activation::validate_gateways_with(prepared, &mut live, &turn, Some(&mut reads)).unwrap();
        for _ in 0..4 {
            OwnedGateway::validate_catalog_read(
                prepared,
                &live,
                plans.each_ref(),
                Some(&mut reads),
            )
            .unwrap();
        }
        activation::validate_gateways_with(prepared, &mut live, &turn, Some(&mut reads)).unwrap();
    });
    assert_eq!((checks.revisions, checks.scoped_revisions), (8, 8));
    assert_eq!(checks.providers, [0, 1, 2, 0, 1, 2]);
    assert_eq!(checks.running.len(), 2 * 9 + 4 * 6);
    let path = live[0].launch.revision.peer(3).unwrap().path().to_owned();
    let original = std::fs::read(&path).unwrap();
    std::fs::write(&path, b"changed live revision").unwrap();
    assert!(
        OwnedGateway::validate_catalog_read(prepared, &live, plans.each_ref(), Some(&mut reads))
            .is_err()
    );
    std::fs::write(&path, original).unwrap();
    OwnedGateway::validate_catalog_read(prepared, &live, plans.each_ref(), Some(&mut reads))
        .unwrap();
    turn.cancelled.store(true, Ordering::Release);
    assert!(
        activation::validate_gateways_with(prepared, &mut live, &turn, Some(&mut reads)).is_err()
    );
    fixture.processes.stop().unwrap();
    assert!(
        OwnedGateway::validate_catalog_read(prepared, &live, plans.each_ref(), Some(&mut reads))
            .is_err()
    );
}

#[test]
fn enrollment_read_requires_an_admitted_stream_token_revision_before_returning_any_row() {
    let _resources = crate::managed::native_test_guard();
    let mut fixture = fixture();
    let floor = crate::managed::native_operation::ManagedTransactionFinality {
        transaction_hash: iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
            b"catalog-has-no-transaction",
        )),
        height: 13,
        block_hash: iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(
            b"catalog-has-no-carrier",
        )),
        block_time_ms: 1,
    };
    let limits = DecodeBudgetContext::new(norito::DecodeLimits::new(1, 1, 1, 1, 1));
    limits.with(|| assert!(fixture.gateways[0].read_renderer().is_none()));
    let mut reads = fixture.gateways[0]
        .read_renderer()
        .unwrap()
        .catalog_launch_reads();
    let (result, checks) =
        trace(|| OwnedGateway::read_enrollments(&fixture.gateways, [floor; 3], Some(&mut reads)));
    assert!(result.is_err());
    assert_eq!((checks.revisions, checks.scoped_revisions), (1, 1));
    assert!(OwnedGateway::read_enrollments(&fixture.gateways, [floor; 3], None).is_err());
    fixture.processes.stop().unwrap();
    assert!(OwnedGateway::read_enrollments(&fixture.gateways, [floor; 3], None).is_err());
}
