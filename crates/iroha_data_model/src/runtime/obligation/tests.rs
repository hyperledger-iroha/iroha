//! Completion captures over a small definition graph: a bundle that answers three interfaces
//! and one addition that rebinds one of them.

use std::collections::BTreeMap;

use iroha_crypto::{Algorithm, KeyPair};

use super::*;
use crate::runtime::definition::{
    CommitmentProfileDescriptorV1, DefinitionIds, EventDescriptorV1, HostProfileDescriptorV1,
    ImplementationCodeV1, ImplementationDescriptorV1, InterfaceDescriptorV1, KernelDescriptorV1,
    ProjectionV1, ResourceLimitsV1, RestrictionEntryV1, SchemaV1, ServiceEntryV1,
    ServicesProfileDescriptorV1, StorageDescriptorV1, StorageShapeV1,
};

type Catalog = BTreeMap<DefinitionId, DefinitionDescriptorV1>;

const TRANSFER: &str = "iroha.test.transfer";
const MINT: &str = "iroha.test.mint";
const LOG: &str = "iroha.test.log";

fn codec(name: &str) -> SchemaV1 {
    SchemaV1::Codec(format!("norito:{name}@0.0.0"))
}

fn publish(catalog: &mut Catalog, descriptor: DefinitionDescriptorV1) -> DefinitionId {
    let id = descriptor.id().expect("valid descriptor");
    catalog.insert(id, descriptor);
    id
}

fn sorted(mut ids: Vec<DefinitionId>) -> Vec<DefinitionId> {
    ids.sort_unstable();
    ids
}

fn interface(catalog: &mut Catalog, wire_id: &str, event: DefinitionId) -> DefinitionId {
    publish(
        catalog,
        DefinitionDescriptorV1::Interface(InterfaceDescriptorV1 {
            wire_id: wire_id.to_owned(),
            payload: codec("test::Payload"),
            rejection_codes: Vec::new(),
            events: vec![event].into(),
            metering_class: "native.test".to_owned(),
            contract_statement: [7; 32],
        }),
    )
}

struct Root {
    catalog: Catalog,
    selection: RootSelectionV1,
    table: DefinitionId,
    host: DefinitionId,
    bundle: DefinitionId,
    fix: DefinitionId,
    interfaces: [DefinitionId; 3],
}

fn implementation(
    catalog: &mut Catalog,
    module: &str,
    answers: Vec<DefinitionId>,
    invokes: Vec<DefinitionId>,
    table: DefinitionId,
    event: DefinitionId,
    services: DefinitionId,
) -> DefinitionId {
    publish(
        catalog,
        DefinitionDescriptorV1::Implementation(ImplementationDescriptorV1 {
            entrypoint: EntrypointV1::Instructions(sorted(answers).into()),
            code: ImplementationCodeV1::Native {
                module: module.to_owned(),
                reference_closure: [8; 32],
            },
            reads: vec![table].into(),
            writes: vec![table].into(),
            scans: DefinitionIds::default(),
            events: vec![event].into(),
            permissions: DefinitionIds::default(),
            parameters: DefinitionIds::default(),
            invokes: sorted(invokes).into(),
            host_profile: None,
            services_profile: services,
            limits: ResourceLimitsV1 {
                max_gas: 1,
                max_effects: 1,
                max_call_depth: 1,
            },
        }),
    )
}

/// A root whose bundle answers `TRANSFER`, `MINT` and `LOG` and invokes all three, with a
/// published fix that answers `LOG` alone. `rebound` binds `LOG` to the fix.
fn root(rebound: bool) -> Root {
    let mut catalog = Catalog::new();
    let kernel = publish(
        &mut catalog,
        DefinitionDescriptorV1::Kernel(KernelDescriptorV1 {
            name: "iroha.test.kernel".to_owned(),
            reference_closure: [1; 32],
        }),
    );
    let commitment_profile = publish(
        &mut catalog,
        DefinitionDescriptorV1::CommitmentProfile(CommitmentProfileDescriptorV1 {
            scheme: "iroha.test.commitment".to_owned(),
            parameters: [2; 32],
        }),
    );
    let services_profile = publish(
        &mut catalog,
        DefinitionDescriptorV1::ServicesProfile(ServicesProfileDescriptorV1 {
            services: vec![ServiceEntryV1 {
                name: "authorization".to_owned(),
                reference_closure: [3; 32],
            }],
        }),
    );
    let table = publish(
        &mut catalog,
        DefinitionDescriptorV1::Storage(StorageDescriptorV1 {
            namespace: "world.test".to_owned(),
            shape: StorageShapeV1::Table {
                key: codec("test::Key"),
            },
            value: codec("test::Value"),
            initial: None,
            invariants: [4; 32],
            projection: ProjectionV1::BareNorito,
        }),
    );
    let event = publish(
        &mut catalog,
        DefinitionDescriptorV1::Event(EventDescriptorV1 {
            name: "iroha.test.event".to_owned(),
            schema: codec("test::Event"),
        }),
    );
    let host = publish(
        &mut catalog,
        DefinitionDescriptorV1::HostProfile(HostProfileDescriptorV1 {
            abi_version: 1,
            abi_hash: [5; 32],
            metering: [6; 32],
        }),
    );
    let interfaces = [TRANSFER, MINT, LOG].map(|wire_id| interface(&mut catalog, wire_id, event));
    let bundle = implementation(
        &mut catalog,
        "iroha.test.bundle",
        interfaces.to_vec(),
        interfaces.to_vec(),
        table,
        event,
        services_profile,
    );
    let fix = implementation(
        &mut catalog,
        "iroha.test.fix",
        vec![interfaces[2]],
        interfaces.to_vec(),
        table,
        event,
        services_profile,
    );
    let mut active = vec![event, host, bundle];
    active.extend(interfaces);
    if rebound {
        active.push(fix);
    }
    let mut bindings: Vec<BindingV1> = [TRANSFER, MINT, LOG]
        .iter()
        .zip(interfaces)
        .map(|(wire_id, interface)| BindingV1 {
            wire_id: (*wire_id).to_owned(),
            interface,
            implementation: if rebound && *wire_id == LOG {
                fix
            } else {
                bundle
            },
        })
        .collect();
    bindings.sort_by(|left, right| left.wire_id.cmp(&right.wire_id));
    let selection = RootSelectionV1 {
        kernel,
        commitment_profile,
        services_profile,
        installed_storage: vec![table],
        active: sorted(active),
        bindings,
        restrictions: Vec::new(),
        completion_closures: Vec::new(),
    };
    selection.check_closure(&catalog).expect("closed selection");
    Root {
        catalog,
        selection,
        table,
        host,
        bundle,
        fix,
        interfaces,
    }
}

fn effects(wire_ids: &[&str]) -> Vec<String> {
    wire_ids
        .iter()
        .map(|wire_id| (*wire_id).to_owned())
        .collect()
}

#[test]
fn native_capture_omits_independent_host_roots_and_preserves_canonical_bindings() {
    let root = root(true);
    let mut native_only = root.selection.clone();
    native_only.active.retain(|id| *id != root.host);
    for wire in [TRANSFER, LOG] {
        let native =
            CompletionCaptureV1::capture_native(&root.selection, &root.catalog, &[wire], 10)
                .unwrap();
        let expected =
            CompletionCaptureV1::capture(&native_only, &root.catalog, &effects(&[wire]), 10)
                .unwrap();
        assert_eq!(native, expected);
        assert!(!native.closure(&root.catalog).unwrap().contains(&root.host));
    }
}

#[test]
fn charged_dependency_runs_keep_first_visits_across_every_carry() {
    let pool = AllocationBudget::new(1 << 20);
    let mut seen = ChargedBuffer::new(4, &pool).unwrap();
    let mut expected = BTreeSet::new();
    for byte in (0..=u8::MAX).rev() {
        let id = DefinitionId([byte; 32]);
        assert!(discover_dependency(&mut seen, id, &pool).unwrap());
        expected.insert(id);
        for &prior in &expected {
            assert!(!discover_dependency(&mut seen, prior, &pool).unwrap());
        }
        assert_eq!(seen.as_slice().len(), expected.len());
        assert_eq!(
            pool.reserved_bytes(),
            seen.capacity() * std::mem::size_of::<DefinitionId>()
        );
    }
    // At a power of two the entire backing is one sorted run.
    assert!(seen.as_slice().iter().eq(&expected));
    drop(seen);
    assert_eq!(pool.reserved_bytes(), 0);
}

// Exercise just the traversal with the ordinary output allocator. The visited set
// must remain funded throughout the calls that materialize the context.
struct MeteredWalk(AllocationBudget);

impl ExecutionSelectionStorage for MeteredWalk {
    type Error = ObligationError;

    fn dependency_scratch(&self) -> Option<ExecutionScratch<'_, Self::Error>> {
        Some((&self.0, |error| panic!("unexpected refusal: {error}")))
    }

    fn begin(&mut self, _: usize) -> Result<(), Self::Error> {
        assert!(self.0.reserved_bytes() > 0);
        Ok(())
    }

    fn array<T>(&mut self, len: usize) -> Result<Vec<T>, Self::Error> {
        assert!(self.0.reserved_bytes() > 0);
        OrdinaryStorage.array(len)
    }
}

/// A root that binds each of its three interfaces to another implementation, and the one
/// implementation [`Root`] does not name.
fn tied_root() -> (Root, DefinitionId) {
    let mut root = root(true);
    let mut alternative = root.catalog[&root.bundle].clone();
    let DefinitionDescriptorV1::Implementation(descriptor) = &mut alternative else {
        unreachable!()
    };
    descriptor.code = ImplementationCodeV1::Native {
        module: "iroha.test.alternative".to_owned(),
        reference_closure: [9; 32],
    };
    let alternate = publish(&mut root.catalog, alternative);
    root.selection.active.push(alternate);
    root.selection.active.sort_unstable();
    root.selection
        .bindings
        .iter_mut()
        .find(|entry| entry.wire_id == MINT)
        .unwrap()
        .implementation = alternate;
    root.selection.check_closure(&root.catalog).unwrap();
    (root, alternate)
}

#[test]
fn charged_dependency_walk_keeps_ties_restrictions_and_canonical_order() {
    let (mut root, alternate) = tied_root();
    let capture =
        CompletionCaptureV1::capture_native(&root.selection, &root.catalog, &[TRANSFER], 10)
            .unwrap();
    assert_eq!(
        capture.default_implementation,
        Some(root.bundle.min(root.fix).min(alternate))
    );
    root.selection.restrictions = sorted(vec![root.host, root.bundle])
        .into_iter()
        .map(|definition| RestrictionEntryV1 {
            definition,
            restriction: RestrictionV1::CompletionOnly(20),
        })
        .collect();
    let mut storage = MeteredWalk(AllocationBudget::new(1 << 20));
    let selection = capture
        .execution_selection_with(&root.selection, &root.catalog, &mut storage)
        .unwrap();
    assert_eq!(
        selection,
        capture
            .execution_selection(&root.selection, &root.catalog)
            .unwrap()
    );
    assert_eq!(selection.bindings, root.selection.bindings);
    assert_eq!(selection.restrictions.len(), 1);
    assert_eq!(selection.restrictions[0].definition, root.bundle);
    assert_eq!(storage.0.reserved_bytes(), 0);
}

#[test]
fn charged_dependency_walk_reports_unpublished_children_before_inactive_parents() {
    let mut root = root(false);
    let capture =
        CompletionCaptureV1::capture_native(&root.selection, &root.catalog, &[TRANSFER], 10)
            .unwrap();
    let mut storage = MeteredWalk(AllocationBudget::new(1 << 20));
    let mut check = |selection: &RootSelectionV1, catalog: &Catalog| {
        let original = capture.execution_selection(selection, catalog).unwrap_err();
        let observed = capture
            .execution_selection_with(selection, catalog, &mut storage)
            .unwrap_err();
        assert_eq!(observed, original);
        assert_eq!(storage.0.reserved_bytes(), 0);
        observed
    };
    let mut without_storage = root.selection.clone();
    without_storage.installed_storage.clear();
    assert!(matches!(
        check(&without_storage, &root.catalog),
        ObligationError::ExecutionContext(_)
    ));
    root.selection.active.retain(|id| *id != root.bundle);
    assert!(matches!(
        check(&root.selection, &root.catalog),
        ObligationError::ExecutionContext(_)
    ));
    // A direct slot lookup would incorrectly stop at the inactive implementation.
    root.catalog.remove(&root.table);
    assert_eq!(
        check(&root.selection, &root.catalog),
        ObligationError::Unpublished(root.table)
    );
    root.catalog.remove(&root.bundle);
    assert_eq!(
        check(&root.selection, &root.catalog),
        ObligationError::Unpublished(root.bundle)
    );
}

/// The outcome of a walk in a pool that may refuse. A refusal keeps no protocol verdict.
#[derive(Debug, PartialEq, Eq)]
enum Attempt {
    Verdict(ObligationError),
    Refused,
}

impl From<ObligationError> for Attempt {
    fn from(error: ObligationError) -> Self {
        Self::Verdict(error)
    }
}

/// Meter every walk and index in a bounded pool, and materialize the result outside it.
struct BoundedWalk(AllocationBudget);

impl ExecutionSelectionStorage for BoundedWalk {
    type Error = Attempt;

    fn dependency_scratch(&self) -> Option<ExecutionScratch<'_, Self::Error>> {
        Some((&self.0, |_| Attempt::Refused))
    }

    fn begin(&mut self, _: usize) -> Result<(), Self::Error> {
        Ok(())
    }

    fn array<T>(&mut self, len: usize) -> Result<Vec<T>, Self::Error> {
        Ok(OrdinaryStorage.array(len)?)
    }
}

/// Retry `attempt` with one more byte until its pool admits it. Every refusal on the way
/// must be a refusal and must return all its charges.
fn admitted_after_every_refusal<T: std::fmt::Debug>(
    mut attempt: impl FnMut(&mut BoundedWalk) -> Result<T, Attempt>,
) -> T {
    let mut storage = BoundedWalk(AllocationBudget::new(0));
    for limit in 0..1 << 16 {
        storage.0.set_limit_bytes(limit);
        let outcome = attempt(&mut storage);
        assert_eq!(storage.0.reserved_bytes(), 0);
        match outcome {
            Ok(value) => {
                assert_ne!(limit, 0, "the first allocation must be charged");
                assert_eq!(storage.0.peak_reserved_bytes(), limit);
                return value;
            }
            Err(outcome) => assert_eq!(outcome, Attempt::Refused, "at {limit} bytes"),
        }
    }
    panic!("the pool never admitted the walk")
}

#[test]
fn charged_captures_match_the_ordinary_ones() {
    let (tied, _) = tied_root();
    for root in [root(false), root(true), tied] {
        for wires in [&[TRANSFER][..], &[LOG], &[MINT, TRANSFER], &[LOG, MINT]] {
            for hosts in [false, true] {
                let ordinary = if hosts {
                    CompletionCaptureV1::capture(
                        &root.selection,
                        &root.catalog,
                        &effects(wires),
                        10,
                    )
                } else {
                    CompletionCaptureV1::capture_native(&root.selection, &root.catalog, wires, 10)
                }
                .unwrap();
                ordinary.validate().unwrap();
                assert_eq!(ordinary.host_profiles.contains(&root.host), hosts);
                let mut storage = MeteredWalk(AllocationBudget::new(1 << 20));
                let charged = CompletionCaptureV1::capture_roots(
                    &root.selection,
                    &root.catalog,
                    wires.iter().copied(),
                    10,
                    hosts,
                    &mut storage,
                )
                .unwrap();
                assert_eq!(charged, ordinary);
                assert_eq!(storage.0.reserved_bytes(), 0);
            }
        }
    }
}

#[test]
fn a_refused_capture_walk_is_no_verdict_and_succeeds_when_the_pool_admits_it() {
    let (root, _) = tied_root();
    let capture = |selection: &RootSelectionV1, storage: &mut BoundedWalk| {
        CompletionCaptureV1::capture_native_with(selection, &root.catalog, &[TRANSFER], 10, storage)
    };
    assert_eq!(
        admitted_after_every_refusal(|storage| capture(&root.selection, storage)),
        CompletionCaptureV1::capture_native(&root.selection, &root.catalog, &[TRANSFER], 10)
            .unwrap()
    );
    // A verdict the ordinary walk reaches is still the verdict once the pool admits the walk.
    let mut unbound = root.selection.clone();
    unbound.bindings.clear();
    let mut storage = BoundedWalk(AllocationBudget::new(1 << 20));
    assert_eq!(
        capture(&unbound, &mut storage),
        Err(Attempt::Verdict(ObligationError::Unbound(
            TRANSFER.to_owned()
        )))
    );
    assert_eq!(storage.0.reserved_bytes(), 0);
}

#[test]
fn a_capture_lists_at_most_its_bound_of_nested_bindings() {
    let mut root = root(false);
    let DefinitionDescriptorV1::Implementation(bundle) = &root.catalog[&root.bundle] else {
        unreachable!()
    };
    let event = bundle.events[0];
    let services = root.selection.services_profile;
    let wires: Vec<_> = (0..2 * MAX_NESTED_BINDINGS + 3)
        .map(|index| format!("iroha.test.wide.{index:03}"))
        .collect();
    let interfaces: Vec<_> = wires
        .iter()
        .map(|wire| interface(&mut root.catalog, wire, event))
        .collect();
    // The default answers more interfaces than the other implementation, whose bindings the
    // capture therefore lists. The other one leads to no interface the default does not.
    let (usual, listed) = interfaces.split_at(MAX_NESTED_BINDINGS + 2);
    let other = implementation(
        &mut root.catalog,
        "iroha.test.wide.other",
        vec![listed[0]],
        Vec::new(),
        root.table,
        event,
        services,
    );
    for (nested, expected) in [
        (MAX_NESTED_BINDINGS, Ok(MAX_NESTED_BINDINGS)),
        (MAX_NESTED_BINDINGS + 1, Err(ObligationError::TooWide)),
    ] {
        let default = implementation(
            &mut root.catalog,
            "iroha.test.wide.default",
            usual.to_vec(),
            interfaces[..usual.len() + nested].to_vec(),
            root.table,
            event,
            services,
        );
        let mut selection = root.selection.clone();
        selection.bindings = wires
            .iter()
            .zip(&interfaces)
            .enumerate()
            .map(|(index, (wire_id, interface))| BindingV1 {
                wire_id: wire_id.clone(),
                interface: *interface,
                implementation: if index < usual.len() { default } else { other },
            })
            .collect();
        let ordinary =
            CompletionCaptureV1::capture_native(&selection, &root.catalog, &[&wires[0]], 10);
        assert_eq!(
            ordinary.clone().map(|capture| capture.nested.len()),
            expected
        );
        let mut storage = BoundedWalk(AllocationBudget::new(1 << 20));
        let charged = CompletionCaptureV1::capture_native_with(
            &selection,
            &root.catalog,
            &[&wires[0]],
            10,
            &mut storage,
        );
        assert_eq!(charged, ordinary.map_err(Attempt::Verdict));
        assert_eq!(storage.0.reserved_bytes(), 0);
    }
}

#[test]
fn a_funded_closure_check_refuses_without_a_verdict_and_then_agrees_with_the_ordinary_one() {
    let before = root(false);
    let after = root(true);
    let capture =
        CompletionCaptureV1::capture_native(&before.selection, &before.catalog, &[TRANSFER], 10)
            .unwrap();
    for (successor, catalog, broken) in [
        (&before.selection, &before.catalog, false),
        (&after.selection, &after.catalog, true),
    ] {
        let ordinary = capture
            .broken_by(&before.selection, successor, catalog)
            .unwrap();
        assert_eq!(ordinary.is_some(), broken);
        assert_eq!(
            admitted_after_every_refusal(|storage| {
                capture.broken_by_with(&before.selection, successor, catalog, storage)
            }),
            ordinary
        );
    }
}

#[test]
fn funded_closures_accumulate_their_union_once() {
    let (root, _) = tied_root();
    let captures = [TRANSFER, LOG].map(|wire| {
        let mut selection = root.selection.clone();
        if wire == LOG {
            // Let the captures differ, so that the second adds a definition of its own.
            selection.active.retain(|id| *id != root.host);
        }
        CompletionCaptureV1::capture(&selection, &root.catalog, &effects(&[wire]), 10).unwrap()
    });
    assert_ne!(captures[0], captures[1]);
    let expected: BTreeSet<_> = captures
        .iter()
        .flat_map(|capture| capture.closure(&root.catalog).unwrap())
        .collect();
    for order in [[0, 1], [1, 0]] {
        let ids = admitted_after_every_refusal(|storage| {
            let scratch = storage.dependency_scratch().unwrap();
            let mut ids = ChargedBuffer::new(0, scratch.0).map_err(scratch.1)?;
            for index in order {
                captures[index].extend_closure(&root.catalog, &mut ids, scratch)?;
            }
            Ok(ids.as_slice().to_vec())
        });
        assert!(ids.iter().eq(&expected));
    }
}

#[test]
fn borrowed_dependencies_keep_declaration_order_and_repeated_edges() {
    use crate::runtime::definition::DefinitionKind as K;
    let root = root(true);
    let mut descriptor = root.catalog[&root.bundle].clone();
    let DefinitionDescriptorV1::Implementation(bundle) = &mut descriptor else {
        unreachable!()
    };
    bundle.host_profile = Some(root.host);
    let event = bundle.events[0];
    let [a, b, c] = {
        let mut ids = root.interfaces;
        ids.sort_unstable();
        ids
    };
    assert_eq!(
        descriptor
            .typed_dependencies()
            .into_iter()
            .collect::<Vec<_>>(),
        [
            (K::Interface, a),
            (K::Interface, b),
            (K::Interface, c),
            (K::Storage, root.table),
            (K::Storage, root.table),
            (K::Event, event),
            (K::Interface, a),
            (K::Interface, b),
            (K::Interface, c),
            (K::HostProfile, root.host),
            (K::ServicesProfile, root.selection.services_profile)
        ]
    );
}

#[test]
fn a_capture_resolves_every_reached_interface_as_its_selection_bound_it() {
    let root = root(true);
    let capture =
        CompletionCaptureV1::capture(&root.selection, &root.catalog, &effects(&[TRANSFER]), 10)
            .expect("capture");
    capture.validate().expect("canonical capture");
    assert_eq!(capture.terminal_effects().collect::<Vec<_>>(), [TRANSFER]);
    assert_eq!(capture.default_implementation, Some(root.bundle));
    assert_eq!(
        capture
            .nested
            .iter()
            .map(|bound| (bound.wire_id.as_str(), bound.implementation))
            .collect::<Vec<_>>(),
        [(LOG, root.fix)],
        "only the interface bound away from the default is listed"
    );
    assert_eq!(capture.host_profiles, [root.host]);
    let resolve = |wire_id: &str, index: usize| {
        capture.implementation_for(wire_id, &root.interfaces[index], &root.catalog)
    };
    assert_eq!(resolve(TRANSFER, 0), Some(root.bundle));
    assert_eq!(resolve(MINT, 1), Some(root.bundle));
    assert_eq!(resolve(LOG, 2), Some(root.fix));
    assert_eq!(
        capture.implementation_for(LOG, &root.interfaces[0], &root.catalog),
        None,
        "a wire ID answered by another interface is outside the closure"
    );
    assert_eq!(
        capture.implementation_for("iroha.test.other", &DefinitionId([9; 32]), &root.catalog),
        None
    );

    let closure = capture.closure(&root.catalog).expect("closure");
    for needed in [
        root.selection.kernel,
        root.selection.commitment_profile,
        root.selection.services_profile,
        root.table,
        root.bundle,
        root.fix,
        root.host,
    ]
    .into_iter()
    .chain(root.interfaces)
    {
        assert!(closure.contains(&needed), "{needed}");
    }
}

#[test]
fn a_capture_survives_the_rebinding_it_predates() {
    let before = root(false);
    let capture = CompletionCaptureV1::capture(
        &before.selection,
        &before.catalog,
        &effects(&[LOG, TRANSFER]),
        10,
    )
    .expect("capture");
    assert_eq!(capture.host_profiles, [before.host]);
    assert!(capture.nested.is_empty());
    // The root later rebinds LOG to the fix. The capture still resolves it to the bundle.
    let after = root(true);
    assert_ne!(
        after.selection.bindings, before.selection.bindings,
        "the root rebound LOG"
    );
    assert_eq!(
        capture.implementation_for(LOG, &after.interfaces[2], &after.catalog),
        Some(before.bundle)
    );
    let closure = capture.closure(&after.catalog).expect("closure");
    assert!(closure.contains(&before.bundle) && closure.contains(&before.host));
    assert!(
        !closure.contains(&after.fix),
        "the closure names what was bound at registration, not the later fix"
    );
    let context = capture
        .execution_selection(&after.selection, &after.catalog)
        .expect("retained captured execution context");
    assert_eq!(context.bindings, before.selection.bindings);
    assert!(!context.active.contains(&after.fix));
    assert_eq!(
        capture
            .broken_by(&before.selection, &context, &after.catalog)
            .unwrap(),
        None
    );
    assert_ne!(context.bindings, after.selection.bindings);
}

#[test]
fn captured_execution_keeps_restrictions_and_requires_every_retained_dependency() {
    let before = root(false);
    let capture = CompletionCaptureV1::capture(
        &before.selection,
        &before.catalog,
        &effects(&[TRANSFER]),
        10,
    )
    .unwrap();
    let after = root(true);
    let mut restricted = after.selection.clone();
    restricted.restrictions = vec![RestrictionEntryV1 {
        definition: before.bundle,
        restriction: RestrictionV1::CompletionOnly(20),
    }];
    let context = capture
        .execution_selection(&restricted, &after.catalog)
        .unwrap();
    assert_eq!(context.restrictions, restricted.restrictions);
    for kind in 0..5 {
        let mut unavailable = after.selection.clone();
        match kind {
            0 => unavailable.active.retain(|id| *id != before.bundle),
            1 => unavailable.installed_storage.clear(),
            2 => unavailable.kernel = DefinitionId([0x71; 32]),
            3 => unavailable.services_profile = DefinitionId([0x72; 32]),
            _ => unavailable.commitment_profile = DefinitionId([0x73; 32]),
        }
        assert!(
            capture
                .execution_selection(&unavailable, &after.catalog)
                .is_err(),
            "{kind}"
        );
    }
    let mut malformed = capture;
    malformed.terminal.clear();
    assert!(
        malformed
            .execution_selection(&after.selection, &after.catalog)
            .is_err()
    );
}

#[test]
fn a_live_obligation_keeps_its_closure_as_it_captured_it() {
    let before = root(false);
    let capture = CompletionCaptureV1::capture(
        &before.selection,
        &before.catalog,
        &effects(&[TRANSFER]),
        10,
    )
    .unwrap();
    let broken = |successor: &RootSelectionV1, catalog: &Catalog| {
        capture
            .broken_by(&before.selection, successor, catalog)
            .expect("published closure")
    };
    assert_eq!(broken(&before.selection, &before.catalog), None);

    // Activating an unrelated implementation changes nothing the closure reaches.
    let after = root(true);
    let mut added = before.selection.clone();
    added.active.push(after.fix);
    added.active.sort_unstable();
    assert_eq!(broken(&added, &after.catalog), None);

    // Rebinding an interface the closure reaches lapses: the bundle invokes LOG.
    let reason = broken(&after.selection, &after.catalog).expect("LOG was rebound");
    assert!(reason.contains(LOG), "{reason}");

    // Disabling or deactivating a captured definition lapses.
    let mut disabled = before.selection.clone();
    disabled.restrictions = vec![RestrictionEntryV1 {
        definition: before.bundle,
        restriction: RestrictionV1::Disabled(20),
    }];
    let reason = broken(&disabled, &before.catalog).expect("the bundle is disabled");
    assert!(reason.contains(&before.bundle.to_string()), "{reason}");
    let mut retired = before.selection.clone();
    retired.installed_storage.clear();
    assert!(broken(&retired, &before.catalog).is_some());
    let mut another_kernel = before.selection.clone();
    another_kernel.kernel = DefinitionId([0xee; 32]);
    assert!(broken(&another_kernel, &before.catalog).is_some());

    // Admission closure and completion-only keep the closure executing.
    let mut restricted = before.selection.clone();
    restricted.restrictions = vec![RestrictionEntryV1 {
        definition: before.bundle,
        restriction: RestrictionV1::CompletionOnly(20),
    }];
    assert_eq!(broken(&restricted, &before.catalog), None);
}

#[test]
fn registering_is_new_work() {
    let root = root(false);
    let capture = |selection: &RootSelectionV1, wire_ids: &[&str]| {
        CompletionCaptureV1::capture(selection, &root.catalog, &effects(wire_ids), 10)
    };
    assert_eq!(
        capture(&root.selection, &["iroha.test.unbound"]),
        Err(ObligationError::Unbound("iroha.test.unbound".to_owned()))
    );
    let restricted = |definition, restriction| {
        let mut selection = root.selection.clone();
        selection.restrictions = vec![RestrictionEntryV1 {
            definition,
            restriction,
        }];
        selection
    };
    for restriction in [
        RestrictionV1::AdmissionClosed(10),
        RestrictionV1::CompletionOnly(3),
        RestrictionV1::Disabled(10),
    ] {
        for definition in [root.bundle, root.interfaces[0]] {
            assert_eq!(
                capture(&restricted(definition, restriction), &[TRANSFER]),
                Err(ObligationError::Restricted(definition)),
                "{restriction:?}"
            );
        }
    }
    assert!(
        capture(
            &restricted(root.interfaces[1], RestrictionV1::AdmissionClosed(10)),
            &[TRANSFER]
        )
        .is_ok(),
        "a restriction elsewhere in the closure does not stop a registration"
    );
    assert!(
        capture(
            &restricted(root.bundle, RestrictionV1::AdmissionClosed(11)),
            &[TRANSFER]
        )
        .is_ok(),
        "a restriction that has not taken effect stops nothing"
    );
    assert!(
        capture(
            &restricted(root.bundle, RestrictionV1::Deprecated(1)),
            &[TRANSFER]
        )
        .is_ok()
    );
}

fn log(message: &str) -> InstructionBox {
    InstructionBox::from(crate::isi::Log::new(crate::Level::INFO, message.to_owned()))
}

#[test]
fn a_registration_commits_to_exact_instructions() {
    let (committed, wire_ids) = terminal_effects(&[log("release"), log("refund")]).unwrap();
    assert_eq!(
        wire_ids,
        [crate::isi::instruction_wire_id(&log("x")).unwrap()]
    );
    assert_eq!(committed.len(), 2);
    assert!(committed[0].envelope < committed[1].envelope);
    assert!(committed.iter().all(|effect| !effect.performed));
    assert_eq!(
        terminal_effect_id(&log("release")),
        terminal_effect_id(&log("release"))
    );
    assert_ne!(
        terminal_effect_id(&log("release")),
        terminal_effect_id(&log("refund")),
        "another payload is another terminal effect"
    );

    let lifecycle = InstructionBox::from(
        crate::isi::runtime_obligation::CompleteRuntimeObligationV1 {
            owner: AccountId::new(
                KeyPair::from_seed(vec![1; 32], Algorithm::Ed25519)
                    .public_key()
                    .clone(),
            ),
        },
    );
    let too_many: Vec<InstructionBox> = (0..=MAX_TERMINAL_EFFECTS)
        .map(|index| log(&format!("effect {index}")))
        .collect();
    for (case, instructions) in [
        ("none", Vec::new()),
        ("repeated", vec![log("release"), log("release")]),
        ("a lifecycle instruction", vec![lifecycle]),
        ("too many", too_many),
    ] {
        assert_eq!(
            terminal_effects(&instructions),
            Err(ObligationError::TerminalEffects),
            "{case}"
        );
    }

    let ok = |kind, expires_ms| check_registration(kind, expires_ms, 1_000);
    assert_eq!(ok(ObligationKindV1::Escrow, 1_001), Ok(()));
    assert_eq!(
        ok(
            ObligationKindV1::PendingConsent,
            1_000 + MAX_OBLIGATION_LIFETIME_MS
        ),
        Ok(())
    );
    for kind in [
        ObligationKindV1::MigrationCursor,
        ObligationKindV1::AmxParticipation,
    ] {
        assert_eq!(ok(kind, 1_001), Err(ObligationError::Kind(kind)));
    }
    for expires_ms in [0, 1_000, 1_001 + MAX_OBLIGATION_LIFETIME_MS] {
        assert_eq!(
            ok(ObligationKindV1::Escrow, expires_ms),
            Err(ObligationError::Expiry)
        );
    }
}

#[test]
fn an_obligation_is_live_until_it_expires_or_performs_every_effect() {
    let root = root(false);
    let owner = AccountId::new(
        KeyPair::from_seed(vec![1; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    let (committed, _) = terminal_effects(&[log("release"), log("refund")]).unwrap();
    let mut record = ObligationRecordV1 {
        owner: owner.clone(),
        contract: None,
        kind: ObligationKindV1::Escrow,
        created_at: 10,
        expires_ms: 5_000,
        capture: CompletionCaptureV1::capture(
            &root.selection,
            &root.catalog,
            &effects(&[TRANSFER]),
            10,
        )
        .unwrap(),
        terminal_effects: committed,
    };
    assert!(record.is_live(4_999));
    assert!(!record.is_live(5_000));
    let release = terminal_effect_id(&log("release")).unwrap();
    let index = record.pending_effect(&release).expect("committed");
    assert_eq!(record.pending_effect(&[0; 32]), None);
    record.terminal_effects[index].performed = true;
    assert_eq!(
        record.pending_effect(&release),
        None,
        "a performed effect lends no capability again"
    );
    assert!(record.is_live(0), "the refund is still to be performed");
    for effect in &mut record.terminal_effects {
        effect.performed = true;
    }
    assert!(!record.is_live(0));

    let bytes = norito::encode_canonical(&record).unwrap();
    assert_eq!(
        norito::decode_canonical::<ObligationRecordV1>(&bytes).unwrap(),
        record
    );
    let json = norito::json::to_json(&record).unwrap();
    assert_eq!(
        norito::json::from_str::<ObligationRecordV1>(&json).unwrap(),
        record
    );

    let id = ObligationId::derive(&owner).unwrap();
    assert_eq!(ObligationId::derive(&owner), Ok(id));
    let another = AccountId::new(
        KeyPair::from_seed(vec![2; 32], Algorithm::Ed25519)
            .public_key()
            .clone(),
    );
    assert_ne!(ObligationId::derive(&another), Ok(id));
    assert_eq!(id.to_string().len(), 64);
}

#[test]
fn a_migration_record_holds_its_barrier_until_the_cutover() {
    let mut record = MigrationRecordV1::started(40);
    assert_eq!(record.status, MigrationStatusV1::Running);
    assert!(record.barrier_holds() && !record.staged() && record.cursor.is_empty());
    for (status, barrier, staged) in [
        (MigrationStatusV1::Running, true, false),
        (MigrationStatusV1::Complete(55), true, true),
        (MigrationStatusV1::Faulted(50), true, false),
        (MigrationStatusV1::CutOver(60), false, true),
        (MigrationStatusV1::Drained(70), false, true),
        (MigrationStatusV1::StaleWrite(65), false, true),
        (MigrationStatusV1::Replaced(52), false, false),
    ] {
        record.status = status;
        assert_eq!(record.barrier_holds(), barrier, "{status:?}");
        assert_eq!(record.staged(), staged, "{status:?}");
    }

    record.cursor = vec![1, 2, 3];
    record.rows = 9;
    record.stages = 3;
    record.status = MigrationStatusV1::Faulted(50);
    let resumed = record.taken_over();
    assert_eq!(resumed.status, MigrationStatusV1::Running);
    assert_eq!(
        (
            resumed.started_at,
            resumed.cursor.as_slice(),
            resumed.rows,
            resumed.stages
        ),
        (40, &[1, 2, 3][..], 9, 3),
        "a replacement resumes from the committed cursor"
    );
    record.status = MigrationStatusV1::Complete(55);
    assert_eq!(record.taken_over().status, MigrationStatusV1::Complete(55));

    let bytes = norito::encode_canonical(&record).unwrap();
    assert_eq!(
        norito::decode_canonical::<MigrationRecordV1>(&bytes).unwrap(),
        record
    );
    let json = norito::json::to_json(&record).unwrap();
    assert_eq!(
        norito::json::from_str::<MigrationRecordV1>(&json).unwrap(),
        record
    );
}
