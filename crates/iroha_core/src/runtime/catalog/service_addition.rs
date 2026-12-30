//! Composition of an explicitly selected native service with existing immutable definitions.
use super::*;

use build_memo::PROJECTION_BATCH;

#[derive(Clone, Debug)]
pub(super) struct Composition {
    pub(super) services: DefinitionId,
    pub(super) replacements: BTreeMap<DefinitionId, DefinitionId>,
    active: Vec<DefinitionId>,
    pub(super) addition: AdditionDefinitions,
}

/// Common service-only projection. The bundle identifies the predecessor's native dependencies.
#[derive(Clone, Debug)]
pub(super) struct Projection {
    pub(super) services: DefinitionId,
    pub(super) replacements: BTreeMap<DefinitionId, DefinitionId>,
    pub(super) bundle: DefinitionId,
}

/// Service changes may additionally own new instructions, interfaces or storage.
pub(super) struct ServiceChange<'a> {
    pub(super) module: &'static str,
    pub(super) services: DefinitionId,
    pub(super) replacements: &'a BTreeMap<DefinitionId, DefinitionId>,
    pub(super) active: &'a [DefinitionId],
    pub(super) addition: Option<&'a AdditionDefinitions>,
}

impl Composition {
    /// Whether the selection includes this service's exact auxiliary interfaces.
    pub(super) fn selects_auxiliary_definitions(&self, selection: &RootSelectionV1) -> bool {
        self.active
            .iter()
            .all(|id| selection.active.binary_search(id).is_ok())
    }

    #[cfg(test)]
    /// All definitions this composition contributes to the compiled catalog.
    pub(super) fn definitions(&self) -> impl Iterator<Item = DefinitionId> + '_ {
        core::iter::once(self.services)
            .chain(self.replacements.values().copied())
            .chain(self.active.iter().copied())
            .chain(self.addition.definitions())
    }
}

impl ReleaseCatalog {
    /// A keyed root may enable source receipts before native AMX capture. Reuse
    /// the AMX-first implementations, including their declared capture storage.
    /// The reverse path adds only an index, never another services profile.
    pub(super) fn compose_native_amx_after_receipts(&mut self) -> Result<(), CatalogError> {
        let missing = || CatalogError::Addition {
            module: additions::NATIVE_AMX_CAPTURE.module.into(),
            reason: "missing compiled native AMX and AXT source receipt composition".into(),
        };
        let mut successors = BTreeMap::new();
        for (profile, amx) in &self.native_amx_capture_compositions {
            let receipts = self
                .axt_receipt_compositions
                .get(profile)
                .ok_or_else(missing)?;
            let combined = self
                .axt_receipt_compositions
                .get(&amx.services)
                .ok_or_else(missing)?;
            let mut replacements = BTreeMap::new();
            for (original, receipt_owner) in &receipts.replacements {
                let amx_owner = amx.replacements.get(original).ok_or_else(missing)?;
                let owner = combined.replacements.get(amx_owner).ok_or_else(missing)?;
                replacements.insert(*receipt_owner, *owner);
            }
            // The Begin and Prepare rebinds belong to the AMX addition itself.
            // Neither is an implementation active in the receipt-only predecessor.
            let mut addition = amx.addition.clone();
            addition.implementation = *combined
                .replacements
                .get(&addition.implementation)
                .ok_or_else(missing)?;
            successors.insert(
                receipts.services,
                Composition {
                    services: combined.services,
                    replacements,
                    active: amx.active.clone(),
                    addition,
                },
            );
        }
        self.native_amx_capture_compositions.extend(successors);
        Ok(())
    }

    /// Parliament can propose C10 only after the root selects its result owner. Reuse the
    /// exact descriptors compiled for the other order (C10 followed by Parliament). Both
    /// compositions preserve the predecessor interfaces, and only C10 widens storage.
    pub(super) fn compose_c10_after_parliament(&mut self) -> Result<(), CatalogError> {
        let mut successors = BTreeMap::new();
        let missing = || CatalogError::Addition {
            module: additions::IVM_C10.module.into(),
            reason: "missing compiled C10 and Parliament composition".into(),
        };
        for (profile, c10) in &self.c10_compositions {
            let Some(parliament) = self.parliament_anonymous_compositions.get(profile) else {
                continue;
            };
            let combined = self
                .parliament_anonymous_compositions
                .get(&c10.services)
                .ok_or_else(missing)?;
            let mut replacements = BTreeMap::new();
            for (old, before) in &parliament.replacements {
                let intermediate = c10.replacements.get(old).ok_or_else(missing)?;
                let after = combined
                    .replacements
                    .get(intermediate)
                    .ok_or_else(missing)?;
                replacements.insert(*before, *after);
            }
            replacements.insert(
                parliament.addition.implementation,
                combined.addition.implementation,
            );
            let mut addition = c10.addition.clone();
            addition.implementation = *combined
                .replacements
                .get(&addition.implementation)
                .ok_or_else(missing)?;
            successors.insert(
                parliament.services,
                Composition {
                    services: combined.services,
                    replacements,
                    active: c10.active.clone(),
                    addition,
                },
            );
        }
        self.c10_compositions.extend(successors);
        Ok(())
    }

    /// Match the auxiliary bindings of a compact trigger witness to the exact
    /// implementations and interfaces compiled for this services profile.
    pub(crate) fn supports_lifecycle_bindings(&self, selection: &RootSelectionV1) -> bool {
        if self.unsupported_stock(selection).is_some() {
            return false;
        }
        // Recover the family before receipt and child service projection. Both
        // keep the auxiliary interfaces. The child also widens storage access.
        let (profile, receipts) = match self.axt_source_receipts_enabled(selection) {
            Ok(false) => (selection.services_profile, None),
            Ok(true) => {
                let Some((prior, projection)) = self
                    .axt_receipt_compositions
                    .iter()
                    .find(|(_, projection)| projection.services == selection.services_profile)
                else {
                    return false;
                };
                (*prior, Some(&projection.replacements))
            }
            Err(_) => return false,
        };
        // A child is founded with lifecycle already installed. Its exact
        // replacements are compiled without a separate lifecycle draft.
        let (profile, child) = self
            .child_admin_compositions
            .iter()
            .find(|(_, composition)| composition.services == profile)
            .map_or((profile, None), |(prior, composition)| {
                (*prior, Some(&composition.replacements))
            });
        let matches = |family: additions::Addition,
                       compiled: Option<&AdditionDefinitions>,
                       required: bool| {
            let mut seen = 0;
            for binding in &selection.bindings {
                let wire = binding.wire_id.as_str();
                if family.instructions.contains(&wire) {
                    let Some(expected) = compiled else {
                        return false;
                    };
                    let mut owner = expected.implementation;
                    for replacements in [child, receipts].into_iter().flatten() {
                        let Some(&projected) = replacements.get(&owner) else {
                            return false;
                        };
                        owner = projected;
                    }
                    if crate::runtime::stock_replay::selected(selection) {
                        owner = self
                            .stock
                            .replacements
                            .get(&owner)
                            .copied()
                            .unwrap_or(owner);
                    }
                    if binding.implementation != owner
                        || expected.interfaces.get(wire) != Some(&binding.interface)
                    {
                        return false;
                    }
                    seen += 1;
                }
            }
            // The data model separately rejects duplicate and split groups.
            seen == family.instructions.len() || (!required && seen == 0)
        };
        let c10 = self
            .c10_compositions
            .values()
            .find(|c| c.services == profile);
        let parliament = self
            .parliament_anonymous_compositions
            .values()
            .find(|c| c.services == profile);
        let contract = self
            .contract_lifecycle_compositions
            .get(&profile)
            .filter(|c| {
                selection.active.binary_search(&c.host).is_ok()
                    && selection
                        .installed_storage
                        .binary_search(&c.registry)
                        .is_ok()
            });
        matches(additions::IVM_C10, c10.map(|c| &c.addition), c10.is_some())
            && matches(
                additions::PARLIAMENT_ANONYMOUS,
                parliament.map(|c| &c.addition),
                parliament.is_some(),
            )
            && matches(
                additions::RUNTIME_LIFECYCLE,
                self.runtime_lifecycle_compositions.get(&profile),
                false,
            )
            && matches(
                additions::CONTRACT_LIFECYCLE,
                contract.map(|c| &c.addition),
                false,
            )
            && self.supports_signing_key_binding(selection)
    }

    /// Rebind a single frozen inventory of native owners to one additional service.
    /// The snapshot holds identities only. A projected profile is never its own input.
    pub(super) fn compose_service_profiles(
        &mut self,
        module: &str,
        service: ServiceEntryV1,
        widen: Option<&AdditionDefinitions>,
    ) -> Result<BTreeMap<DefinitionId, Projection>, CatalogError> {
        let failure = |reason: &str| CatalogError::Addition {
            module: module.into(),
            reason: reason.into(),
        };
        let mut native = BTreeMap::<_, (Option<DefinitionId>, Vec<_>)>::new();
        for (id, descriptor) in &self.definitions {
            if let DefinitionDescriptorV1::Implementation(implementation) = descriptor
                && let ImplementationCodeV1::Native { module, .. } = &implementation.code
            {
                // The first matching bundle in definition-ID order supplies this
                // family's dependencies. Record it while the descriptor is borrowed.
                let (bundle, owners) = native.entry(implementation.services_profile).or_default();
                if bundle.is_none()
                    && matches!(
                        module.as_str(),
                        BASELINE_MODULE | LIFECYCLE_MODULE | "iroha.ironwood.v1"
                    )
                {
                    *bundle = Some(*id);
                }
                owners.push(*id);
            }
        }
        let mut projections = BTreeMap::new();
        let mut restricted_reads = BTreeMap::new();
        // Every projection here declares the same extra storage. Equal predecessor
        // lists therefore share one widened list, including across service profiles.
        let mut access =
            widen.map(|base| build_memo::AccessProjection::new(base.storage.values().copied()));
        // These replacements are independent across the frozen inventory. Group
        // adjacent families so a cold validator doesn't wake and join the whole
        // catalog pool once per service profile. Keep only one batch of descriptors.
        let mut descriptors = Vec::with_capacity(PROJECTION_BATCH);
        let mut published = Vec::new();
        let mut families = Vec::new();
        for (profile, (bundle, owners)) in native {
            let Some(DefinitionDescriptorV1::ServicesProfile(services)) =
                self.definitions.get(&profile)
            else {
                continue;
            };
            if services
                .services
                .iter()
                .any(|entry| entry.name == service.name)
            {
                continue;
            }
            let Some(bundle) = bundle else {
                continue;
            };
            let mut services = services.clone();
            services.services.push(service.clone());
            services.services.sort_by(|a, b| a.name.cmp(&b.name));
            let services = self.publish(DefinitionDescriptorV1::ServicesProfile(services))?;
            let first = published.len() + descriptors.len();
            for id in &owners {
                let Some(DefinitionDescriptorV1::Implementation(mut implementation)) =
                    self.definitions.get(id).cloned()
                else {
                    return Err(failure("missing native service implementation"));
                };
                implementation.services_profile = services;
                if let Some(access) = &mut access {
                    for touched in [
                        &mut implementation.reads,
                        &mut implementation.writes,
                        &mut implementation.scans,
                    ] {
                        *touched = access.project(touched, &mut self.memo);
                    }
                }
                descriptors.push(DefinitionDescriptorV1::Implementation(implementation));
                if descriptors.len() == PROJECTION_BATCH {
                    let batch =
                        std::mem::replace(&mut descriptors, Vec::with_capacity(PROJECTION_BATCH));
                    published.extend(self.publish_projections(batch)?);
                }
            }
            families.push((profile, services, bundle, owners, first));
        }
        if !descriptors.is_empty() {
            published.extend(self.publish_projections(descriptors)?);
        }
        for (profile, services, bundle, owners, first) in families {
            let ids = &published[first..first + owners.len()];
            let replacements: BTreeMap<_, _> =
                owners.into_iter().zip(ids.iter().copied()).collect();
            // Keep each permission bundle paired with its exact restricted-read
            // successor across service orders. Escrow and Parliament project both
            // owners even when the root has not selected delegation. Delegation
            // still requires a governed rebind of all four permission and role wires.
            if module == additions::NATIVE_ESCROW_CAPTURE.module
                || module == additions::NATIVE_AMX_CAPTURE.module
                || module == additions::PARLIAMENT_ANONYMOUS.module
                || module == iroha_data_model::runtime::axt_source_receipts::MODULE
            {
                // Look up only the owners of this profile. Both maps sort by the
                // predecessor ID, so the intersection keeps the same order.
                for (before, &after) in &replacements {
                    let Some(addition) = self.restricted_read_compositions.get(before) else {
                        continue;
                    };
                    let mut successor = addition.clone();
                    successor.implementation =
                        *replacements.get(&addition.implementation).ok_or_else(|| {
                            failure("missing service-bound restricted-read successor")
                        })?;
                    restricted_reads.insert(after, successor);
                }
            }
            // Index the same lifecycle owner a root would select if it installed the
            // lifecycle tables first. This publishes no extra descriptor and installs
            // neither the registry nor its independently governed contract bridge.
            if (module == additions::IVM_C10.module
                || module == additions::NATIVE_AMX_CAPTURE.module
                || module == iroha_data_model::runtime::axt_source_receipts::MODULE
                || module == additions::RUNTIME_RETIREMENT.module
                || module == additions::PARLIAMENT_ANONYMOUS.module)
                && let Some(mut lifecycle) =
                    self.runtime_lifecycle_compositions.get(&profile).cloned()
            {
                lifecycle.implementation = *replacements
                    .get(&lifecycle.implementation)
                    .ok_or_else(|| failure("missing kernel lifecycle replacement"))?;
                self.runtime_lifecycle_compositions
                    .insert(services, lifecycle);
                if let Some(mut bridge) =
                    self.contract_lifecycle_compositions.get(&profile).cloned()
                {
                    bridge.addition.implementation = *replacements
                        .get(&bridge.addition.implementation)
                        .ok_or_else(|| failure("missing contract lifecycle replacement"))?;
                    self.contract_lifecycle_compositions
                        .insert(services, bridge);
                }
            }
            projections.insert(
                profile,
                Projection {
                    services,
                    replacements,
                    bundle,
                },
            );
        }
        self.restricted_read_compositions.extend(restricted_reads);
        Ok(projections)
    }

    /// Compile every currently supported native service family before publishing migrations.
    ///
    /// With `widen_replacements`, every replaced native implementation also declares the
    /// addition's storage; without it, each keeps exactly its predecessor's dependencies and
    /// only the addition's own implementation declares that storage.
    pub(super) fn compose_service_addition(
        &mut self,
        module: &str,
        service: ServiceEntryV1,
        event: Option<DefinitionId>,
        widen_replacements: bool,
    ) -> Result<BTreeMap<DefinitionId, Composition>, CatalogError> {
        let Some(base) = self
            .additions
            .iter()
            .find(|addition| addition.module == module)
            .cloned()
        else {
            return Ok(BTreeMap::new());
        };
        let profiles =
            self.compose_service_profiles(module, service, widen_replacements.then_some(&base))?;
        let mut compositions = BTreeMap::new();
        let mut access = build_memo::AccessProjection::new(base.storage.values().copied());
        let mut openings = BTreeMap::<DefinitionIds, BTreeMap<&'static str, DefinitionId>>::new();
        let failure = |reason: &str| CatalogError::Addition {
            module: module.into(),
            reason: reason.into(),
        };
        for (
            profile,
            Projection {
                services,
                replacements,
                bundle,
            },
        ) in profiles
        {
            let Some(DefinitionDescriptorV1::Implementation(bundle)) =
                self.definitions.get(&bundle).cloned()
            else {
                return Err(failure("service family has no native bundle"));
            };
            let mut events = bundle.events;
            declare(&mut events, event);
            let mut interfaces = BTreeMap::new();
            for (wire, id) in &base.interfaces {
                let Some(DefinitionDescriptorV1::Interface(mut interface)) =
                    self.definitions.get(id).cloned()
                else {
                    return Err(failure("service addition interface is not compiled"));
                };
                interface.events.clone_from(&events);
                interfaces.insert(
                    *wire,
                    self.publish(DefinitionDescriptorV1::Interface(interface))?,
                );
            }
            // The wire set belongs to this addition. For the same validated
            // invocation list, reuse its first matching interface per wire.
            let rebinds = if base.rebinds.is_empty() {
                BTreeMap::new()
            } else if let Some(held) = openings.get(&bundle.invokes) {
                held.clone()
            } else {
                let mut resolved = BTreeMap::new();
                for &wire in base.rebinds.keys() {
                    let interface = bundle.invokes.iter().find(|id| matches!(self.definitions.get(id),
                        Some(DefinitionDescriptorV1::Interface(interface)) if interface.wire_id == wire))
                        .copied().ok_or_else(|| failure("service family lacks its opening interface"))?;
                    resolved.insert(wire, interface);
                }
                openings.insert(bundle.invokes.clone(), resolved.clone());
                resolved
            };
            let Some(DefinitionDescriptorV1::Implementation(mut implementation)) =
                self.definitions.get(&base.implementation).cloned()
            else {
                return Err(failure("service addition implementation is not compiled"));
            };
            implementation.entrypoint = EntrypointV1::Instructions(sorted(
                interfaces
                    .values()
                    .chain(rebinds.values())
                    .copied()
                    .collect(),
            ));
            implementation.services_profile = services;
            implementation.reads = access.project(&bundle.reads, &mut self.memo);
            implementation.writes = access.project(&bundle.writes, &mut self.memo);
            implementation.scans = access.project(&bundle.scans, &mut self.memo);
            implementation.events = events;
            // This registration handler is native. The root selects the VM host separately.
            implementation.permissions = bundle.permissions;
            implementation.parameters = bundle.parameters;
            // Rebind-only additions such as native AMX inherit the already
            // sorted list intact. Only newly published interfaces extend it.
            implementation.invokes = bundle.invokes;
            declare(&mut implementation.invokes, interfaces.values().copied());
            let implementation =
                self.publish(DefinitionDescriptorV1::Implementation(implementation))?;
            compositions.insert(
                profile,
                Composition {
                    services,
                    replacements,
                    active: event.into_iter().collect(),
                    addition: AdditionDefinitions {
                        module: base.module,
                        implementation,
                        interfaces,
                        rebinds,
                        storage: base.storage.clone(),
                        kernel: None,
                    },
                },
            );
        }
        Ok(compositions)
    }

    /// Draft the selected predecessor's bindings and storage. Close the specified
    /// admission interfaces before computing the successor selection and change-set identity.
    #[expect(
        clippy::too_many_arguments,
        reason = "the draft binds the release composition, authenticated predecessor, and scheduling inputs"
    )]
    pub(super) fn draft_service_addition(
        &self,
        composition: &Composition,
        current: &RootSelectionV1,
        published: &impl DefinitionLookup,
        network: NetworkId,
        effective_height: u64,
        qualification: [u8; 32],
        close_admission: &[&str],
    ) -> Result<ChangeSetV1, CatalogError> {
        self.draft_service_change(
            ServiceChange {
                module: composition.addition.module,
                services: composition.services,
                replacements: &composition.replacements,
                active: &composition.active,
                addition: Some(&composition.addition),
            },
            current,
            published,
            network,
            effective_height,
            qualification,
            close_admission,
        )
    }

    /// Apply a profile projection to all active native bindings, including Stock and hooks.
    #[expect(
        clippy::too_many_arguments,
        reason = "compiled owner, original selection, publication scope and scheduling inputs"
    )]
    pub(super) fn draft_service_change(
        &self,
        composition: ServiceChange<'_>,
        current: &RootSelectionV1,
        published: &impl DefinitionLookup,
        network: NetworkId,
        effective_height: u64,
        qualification: [u8; 32],
        close_admission: &[&str],
    ) -> Result<ChangeSetV1, CatalogError> {
        current.check_closure(&self.definitions)?;
        let failure = |reason: &str| CatalogError::Addition {
            module: composition.module.into(),
            reason: reason.into(),
        };
        // Once the Stock migration has retired, a later services change must select the
        // same storage owners as applying those services before the Stock cutover.
        let mut projected;
        let stock = crate::runtime::stock_replay::selected(current);
        let owner = |id: &DefinitionId| {
            if stock {
                self.stock.replacements.get(id).copied().unwrap_or(*id)
            } else {
                *id
            }
        };
        let replacements = if stock {
            let before = self
                .stock
                .owners
                .get(&current.services_profile)
                .ok_or_else(|| failure("missing selected Stock checkpoint owner"))?;
            let after = self
                .stock
                .owners
                .get(&composition.services)
                .ok_or_else(|| failure("the services have no Stock checkpoint owner"))?;
            if before.interfaces != after.interfaces || self.unsupported_stock(current).is_some() {
                return Err(failure(
                    "service composition changes the Stock checkpoint interface",
                ));
            }
            projected = composition
                .replacements
                .iter()
                .map(|(old, new)| (owner(old), owner(new)))
                .collect::<BTreeMap<_, _>>();
            projected.insert(before.implementation, after.implementation);
            &projected
        } else {
            composition.replacements
        };
        let addition = composition.addition;
        let mut successor = current.clone();
        successor.services_profile = composition.services;
        let mut transitions = Vec::new();
        for storage in addition.into_iter().flat_map(|a| a.storage.values()) {
            if current.installed_storage.binary_search(storage).is_ok() {
                return Err(failure("service addition storage is already installed"));
            }
            successor.installed_storage.push(*storage);
            transitions.push(SelectionTransitionV1::InstallStorage(*storage));
        }
        successor.installed_storage = sorted(successor.installed_storage);
        for id in &mut successor.active {
            if matches!(
                self.definitions.get(id),
                Some(DefinitionDescriptorV1::Implementation(_))
            ) {
                if current
                    .restrictions
                    .iter()
                    .any(|entry| entry.definition == *id)
                {
                    return Err(failure(
                        "resolve restrictions on replaced implementations before the services transition",
                    ));
                }
                let replacement = replacements.get(id).ok_or_else(|| {
                    failure("selected implementation has no compiled service successor")
                })?;
                transitions.push(SelectionTransitionV1::Restrict {
                    definition: *id,
                    restriction: RestrictionKindV1::Disabled,
                });
                transitions.push(SelectionTransitionV1::Deactivate(*id));
                transitions.push(SelectionTransitionV1::Activate(*replacement));
                *id = *replacement;
            }
        }
        for id in addition
            .into_iter()
            .flat_map(|a| {
                a.interfaces
                    .values()
                    .copied()
                    .chain([owner(&a.implementation)])
            })
            .chain(composition.active.iter().copied())
        {
            successor.active.push(id);
            transitions.push(SelectionTransitionV1::Activate(id));
        }
        successor.active = sorted(successor.active);
        for binding in &mut successor.bindings {
            binding.implementation = *replacements
                .get(&binding.implementation)
                .ok_or_else(|| failure("selected binding has no compiled service successor"))?;
        }
        if let Some(addition) = addition {
            for (wire, interface) in addition.interfaces.iter().chain(&addition.rebinds) {
                successor
                    .bindings
                    .retain(|binding| binding.wire_id != *wire);
                successor.bindings.push(BindingV1 {
                    wire_id: (*wire).into(),
                    interface: *interface,
                    implementation: owner(&addition.implementation),
                });
            }
        }
        successor.bindings.sort_by(|a, b| a.wire_id.cmp(&b.wire_id));
        transitions.extend(
            successor
                .bindings
                .iter()
                .cloned()
                .map(SelectionTransitionV1::Bind),
        );
        transitions.push(SelectionTransitionV1::SetServicesProfile(
            composition.services,
        ));
        for binding in &current.bindings {
            if !close_admission.contains(&binding.wire_id.as_str()) {
                continue;
            }
            let closed = RestrictionEntryV1 {
                definition: binding.interface,
                restriction: RestrictionKindV1::AdmissionClosed.at(effective_height),
            };
            match successor
                .restrictions
                .binary_search_by_key(&binding.interface, |r| r.definition)
            {
                Ok(index) => {
                    use iroha_data_model::runtime::definition::RestrictionV1;
                    match successor.restrictions[index].restriction {
                        RestrictionV1::Deprecated(_) => successor.restrictions[index] = closed,
                        RestrictionV1::AdmissionClosed(from)
                        | RestrictionV1::CompletionOnly(from)
                        | RestrictionV1::Disabled(from)
                            if from <= effective_height =>
                        {
                            continue;
                        }
                        _ => {
                            return Err(failure(
                                "admission restriction starts after the effective height",
                            ));
                        }
                    }
                }
                Err(index) => successor.restrictions.insert(index, closed),
            }
            transitions.push(SelectionTransitionV1::Restrict {
                definition: binding.interface,
                restriction: RestrictionKindV1::AdmissionClosed,
            });
        }
        successor.check_closure(&self.definitions)?;
        let needed: BTreeSet<_> = successor
            .active
            .iter()
            .chain(&successor.installed_storage)
            .copied()
            .chain([
                successor.kernel,
                successor.commitment_profile,
                successor.services_profile,
            ])
            .collect();
        let publish = needed
            .into_iter()
            .filter(|id| published.definition(id).is_none())
            .map(|id| self.definitions[&id].clone())
            .collect();
        let change = ChangeSetV1 {
            network,
            root: RootScopeV1::Universal,
            predecessor: current.id()?,
            successor: successor.id()?,
            effective_height,
            publish,
            transitions,
            qualification,
        };
        change
            .apply(current, published)
            .map_err(|error| failure(&error.to_string()))?;
        Ok(change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escrow_keeps_both_sides_of_each_restricted_read_transition() {
        let catalog = release_catalog().unwrap();
        let mut pairs = 0;
        for family in catalog.native_escrow_capture_compositions.values() {
            for (predecessor, captured) in &family.replacements {
                let Some(restricted) = catalog.restricted_read_compositions.get(predecessor) else {
                    continue;
                };
                let next = &catalog.restricted_read_compositions[captured];
                assert_eq!(
                    next.implementation,
                    family.replacements[&restricted.implementation]
                );
                assert_eq!(next.rebinds, restricted.rebinds);
                assert_eq!(next.interfaces, restricted.interfaces);
                pairs += 1;
            }
        }
        assert!(pairs > 1);
    }

    #[test]
    fn every_consent_family_inherits_its_original_events_and_invocations() {
        let catalog = release_catalog().unwrap();
        assert!(catalog.deferred_consent_compositions.len() > 1);
        for (profile, family) in &catalog.deferred_consent_compositions {
            let id = family
                .replacements
                .keys()
                .find(|id| {
                    matches!(
                        catalog.native_module(id),
                        Some(BASELINE_MODULE | LIFECYCLE_MODULE | "iroha.ironwood.v1")
                    )
                })
                .unwrap();
            let DefinitionDescriptorV1::Implementation(bundle) = &catalog.definitions[id] else {
                panic!("expected a native bundle");
            };
            let DefinitionDescriptorV1::Implementation(owner) =
                &catalog.definitions[&family.addition.implementation]
            else {
                panic!("expected a consent owner");
            };
            assert_eq!(bundle.services_profile, *profile);
            assert_eq!(owner.services_profile, family.services);
            assert_eq!(owner.events, bundle.events);
            let invokes: DefinitionIds = sorted(
                bundle
                    .invokes
                    .iter()
                    .chain(family.addition.interfaces.values())
                    .copied()
                    .collect(),
            );
            assert_eq!(owner.invokes, invokes);
            assert!(family.addition.rebinds.is_empty());
        }
    }

    #[test]
    fn projected_services_keep_the_first_bundle_and_exact_opening_interfaces() {
        let catalog = release_catalog().unwrap();
        let first_bundle = |owners: &BTreeMap<DefinitionId, DefinitionId>| {
            owners
                .keys()
                .copied()
                .find(|id| {
                    matches!(
                        catalog.native_module(id),
                        Some(BASELINE_MODULE | LIFECYCLE_MODULE | "iroha.ironwood.v1")
                    )
                })
                .expect("native bundle")
        };
        let implementation = |id: DefinitionId| {
            let DefinitionDescriptorV1::Implementation(owner) = &catalog.definitions[&id] else {
                panic!("expected an implementation")
            };
            owner
        };
        let mut families = 0;
        let mut invocations = BTreeSet::new();
        // The AMX projection for a profile already carrying receipts uses the
        // reverse composition. Check the original compiler inputs here.
        for (profile, projection) in &catalog.axt_receipt_compositions {
            assert_eq!(projection.bundle, first_bundle(&projection.replacements));
            let Some(amx) = catalog.native_amx_capture_compositions.get(profile) else {
                continue;
            };
            let bundle = implementation(first_bundle(&amx.replacements));
            let successor = implementation(amx.addition.implementation);
            assert_eq!(successor.services_profile, amx.services);
            assert_eq!(successor.invokes, bundle.invokes);
            assert_eq!(successor.events, bundle.events);
            for &wire in additions::NATIVE_AMX_CAPTURE.rebinds {
                let original = bundle.invokes.iter().find(|id| matches!(
                    catalog.definitions.get(id),
                    Some(DefinitionDescriptorV1::Interface(interface)) if interface.wire_id == wire
                )).unwrap();
                assert_eq!(&amx.addition.rebinds[wire], original);
            }
            invocations.insert(&bundle.invokes);
            families += 1;
        }
        assert!(
            families > invocations.len(),
            "exercise repeated opening lists"
        );

        let c10 = &catalog.c10_compositions[&catalog.baseline.services_profile];
        let bundle = implementation(first_bundle(&c10.replacements));
        let successor = implementation(c10.addition.implementation);
        let events: DefinitionIds =
            sorted(bundle.events.iter().chain(&c10.active).copied().collect());
        assert_eq!(successor.events, events);
        let invokes: DefinitionIds = sorted(
            bundle
                .invokes
                .iter()
                .chain(c10.addition.interfaces.values())
                .copied()
                .collect(),
        );
        assert_eq!(successor.invokes, invokes);
        for id in c10.addition.interfaces.values() {
            let DefinitionDescriptorV1::Interface(interface) = &catalog.definitions[id] else {
                panic!("expected an interface")
            };
            assert_eq!(interface.events, events);
        }
    }
}
