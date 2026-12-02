//! Independently governed private-root bindings for validator floors and retirement receipts.
use super::*;
use iroha_data_model::{
    isi::{
        runtime_boundary::RaiseRuntimeStartupFloorV1, runtime_retirement::RetireRuntimeDefinitionV1,
    },
    runtime::{
        child_admin::{CHILD_ADMIN_SERVICE_CLOSURE_V1, CHILD_ADMIN_SERVICE_V1},
        retirement::{SERVICE, SERVICE_CLOSURE},
    },
};

/// The two reviewed scope owners, installed together on a founded child.
pub(crate) const MODULE: &str = "iroha.runtime.child_retirement.v1";

fn failure(reason: impl Into<String>) -> CatalogError {
    CatalogError::Addition {
        module: MODULE.into(),
        reason: reason.into(),
    }
}

fn owner(wire: &str) -> Option<&'static str> {
    match wire {
        RaiseRuntimeStartupFloorV1::WIRE_ID => Some(additions::RUNTIME_LIFECYCLE.module),
        RetireRuntimeDefinitionV1::WIRE_ID => Some(additions::RUNTIME_RETIREMENT.module),
        _ => None,
    }
}

/// The wrapper retains every resource declaration of its original. Its distinct code closure
/// commits the exact predecessor, and its sole instruction entrypoint narrows the scope review.
fn scoped(
    original_id: DefinitionId,
    original: &ImplementationDescriptorV1,
    interface: DefinitionId,
    authority_storage: DefinitionId,
) -> DefinitionDescriptorV1 {
    let mut descriptor = original.clone();
    descriptor.entrypoint = EntrypointV1::Instructions(vec![interface]);
    if let Err(index) = descriptor.reads.binary_search(&authority_storage) {
        descriptor.reads.insert(index, authority_storage);
    }
    let mut code = b"iroha:child-retirement:v1:direct-local-floor-and-governed-exclusion:".to_vec();
    code.extend_from_slice(&original_id.0);
    descriptor.code = ImplementationCodeV1::Native {
        module: MODULE.into(),
        reference_closure: iroha_crypto::Hash::new(code).into(),
    };
    DefinitionDescriptorV1::Implementation(descriptor)
}

impl ReleaseCatalog {
    /// Attach only the two exact handlers to service compositions already containing both owners.
    pub(super) fn compile_child_retirement(&mut self) -> Result<(), CatalogError> {
        let Some(&authority_storage) = self.world_storage.get("world.runtime_child_admin_state")
        else {
            return Ok(());
        };
        let mut descriptors = Vec::new();
        for (id, item) in &self.definitions {
            let DefinitionDescriptorV1::Implementation(implementation) = item else {
                continue;
            };
            let ImplementationCodeV1::Native { module, .. } = &implementation.code else {
                continue;
            };
            if module != additions::RUNTIME_LIFECYCLE.module
                && module != additions::RUNTIME_RETIREMENT.module
            {
                continue;
            }
            let EntrypointV1::Instructions(interfaces) = &implementation.entrypoint else {
                continue;
            };
            let Some(DefinitionDescriptorV1::ServicesProfile(profile)) =
                self.definitions.get(&implementation.services_profile)
            else {
                continue;
            };
            if ![CHILD_ADMIN_SERVICE_V1, SERVICE]
                .iter()
                .all(|name| profile.services.iter().any(|s| s.name == *name))
            {
                continue;
            }
            for interface in interfaces {
                if let Some(DefinitionDescriptorV1::Interface(i)) = self.definitions.get(interface)
                    && owner(&i.wire_id) == Some(module.as_str())
                {
                    descriptors.push(scoped(*id, implementation, *interface, authority_storage));
                }
            }
        }
        for descriptor in descriptors {
            self.publish(descriptor)?;
        }
        Ok(())
    }

    /// Draft the explicit child scope bindings using the original retirement activation, or
    /// only the bindings if the child already selected the retirement service.
    pub(super) fn draft_child_retirement(
        &self,
        current: &RootSelectionV1,
        published: &impl DefinitionLookup,
        network: NetworkId,
        effective_height: u64,
        qualification: [u8; 32],
    ) -> Result<ChangeSetV1, CatalogError> {
        if !self.service_enabled(
            current.services_profile,
            CHILD_ADMIN_SERVICE_V1,
            iroha_crypto::Hash::new(CHILD_ADMIN_SERVICE_CLOSURE_V1).into(),
        )? {
            return Err(failure(
                "child retirement requires the selected child administrator service",
            ));
        }
        let mut change = if self.service_enabled(
            current.services_profile,
            SERVICE,
            iroha_crypto::Hash::new(SERVICE_CLOSURE).into(),
        )? {
            let predecessor = current.id()?;
            ChangeSetV1 {
                network,
                root: RootScopeV1::Universal,
                predecessor,
                successor: predecessor,
                effective_height,
                qualification,
                publish: Vec::new(),
                transitions: Vec::new(),
            }
        } else {
            self.draft_retirement(current, published, network, effective_height, qualification)?
        };
        let mut successor = change
            .apply(current, published)
            .map_err(|e| failure(e.to_string()))?
            .selection;
        let mut publications = BTreeMap::new();
        for descriptor in std::mem::take(&mut change.publish) {
            publications.insert(descriptor.id()?, descriptor);
        }
        let mut replaced = false;
        for wire in [
            RaiseRuntimeStartupFloorV1::WIRE_ID,
            RetireRuntimeDefinitionV1::WIRE_ID,
        ] {
            let binding = successor
                .bindings
                .iter_mut()
                .find(|binding| binding.wire_id == wire)
                .ok_or_else(|| failure("missing child retirement instruction binding"))?;
            let Some(DefinitionDescriptorV1::Implementation(original)) =
                self.definitions.get(&binding.implementation)
            else {
                return Err(failure("unknown child retirement predecessor"));
            };
            let module = self.native_module(&binding.implementation);
            if module == Some(MODULE) {
                continue;
            }
            if module != owner(wire) {
                return Err(failure("child retirement binding has another predecessor"));
            }
            if successor
                .restrictions
                .iter()
                .any(|entry| entry.definition == binding.implementation)
            {
                return Err(failure(
                    "resolve restrictions on the predecessor before rebinding child retirement",
                ));
            }
            let descriptor = scoped(
                binding.implementation,
                original,
                binding.interface,
                self.world_storage["world.runtime_child_admin_state"],
            );
            let id = descriptor.id()?;
            if self.definitions.get(&id) != Some(&descriptor) {
                return Err(failure(
                    "child retirement wrapper is not implemented by this release",
                ));
            }
            if published.definition(&id).is_none() {
                publications.insert(id, descriptor);
            }
            if let Err(index) = successor.active.binary_search(&id) {
                successor.active.insert(index, id);
                change.transitions.push(SelectionTransitionV1::Activate(id));
            }
            binding.implementation = id;
            change
                .transitions
                .push(SelectionTransitionV1::Bind(binding.clone()));
            replaced = true;
        }
        if !replaced {
            return Err(failure("child retirement bindings are already selected"));
        }
        change.publish = publications.into_values().collect();
        change.successor = successor.id()?;
        change
            .apply(current, published)
            .map_err(|e| failure(e.to_string()))?;
        Ok(change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn child_retirement_preserves_restrictions_on_each_original_binding() {
        use iroha_data_model::runtime::definition::{RestrictionEntryV1, RestrictionV1};

        let catalog = release_catalog().unwrap();
        let (child, mut published) = catalog.child_foundation().unwrap();
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new(b"child retirement containment"),
        ));
        let ordinary = catalog
            .activation(
                additions::RUNTIME_RETIREMENT.module,
                &child,
                &published,
                network,
                5,
                [4; 32],
            )
            .unwrap()
            .apply(&child, &published)
            .unwrap();
        published.extend(ordinary.published);
        for wire in [
            RaiseRuntimeStartupFloorV1::WIRE_ID,
            RetireRuntimeDefinitionV1::WIRE_ID,
        ] {
            let predecessor = ordinary
                .selection
                .bindings
                .iter()
                .find(|binding| binding.wire_id == wire)
                .unwrap()
                .implementation;
            for restriction in [
                RestrictionV1::Deprecated(5),
                RestrictionV1::AdmissionClosed(6),
                RestrictionV1::CompletionOnly(7),
                RestrictionV1::Disabled(8),
            ] {
                let mut selected = ordinary.selection.clone();
                selected.restrictions.push(RestrictionEntryV1 {
                    definition: predecessor,
                    restriction,
                });
                selected.restrictions.sort_by_key(|entry| entry.definition);
                selected.check_closure(&published).unwrap();
                let refusal = catalog
                    .activation(MODULE, &selected, &published, network, 7, [8; 32])
                    .unwrap_err();
                assert!(
                    matches!(refusal, CatalogError::Addition { ref module, ref reason }
                        if module == MODULE && reason.contains("restrictions on the predecessor")),
                    "{wire}: {refusal}"
                );
            }
        }
    }

    #[test]
    fn child_retirement_selects_the_same_two_bindings_after_ordinary_retirement() {
        let catalog = release_catalog().unwrap();
        let (child, mut published) = catalog.child_foundation().unwrap();
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new(b"child retirement draft"),
        ));
        let activate =
            |module: &str,
             selection: &RootSelectionV1,
             published: &BTreeMap<DefinitionId, DefinitionDescriptorV1>| {
                catalog
                    .activation(module, selection, published, network, 5, [4; 32])
                    .unwrap()
                    .apply(selection, published)
                    .unwrap()
            };
        assert!(
            catalog
                .activation(MODULE, &catalog.baseline, &published, network, 5, [4; 32])
                .is_err()
        );
        let scoped = activate(MODULE, &child, &published);
        let ordinary = activate(additions::RUNTIME_RETIREMENT.module, &child, &published);
        assert_eq!(
            scoped.selection.bindings.len(),
            ordinary.selection.bindings.len()
        );
        let mut changed = Vec::new();
        for (after, before) in scoped
            .selection
            .bindings
            .iter()
            .zip(&ordinary.selection.bindings)
        {
            if after != before {
                assert_eq!(after.wire_id, before.wire_id);
                assert_eq!(after.interface, before.interface);
                assert_eq!(catalog.native_module(&after.implementation), Some(MODULE));
                changed.push(after.wire_id.as_str());
            }
        }
        assert_eq!(
            changed,
            [
                RaiseRuntimeStartupFloorV1::WIRE_ID,
                RetireRuntimeDefinitionV1::WIRE_ID
            ]
        );
        published.extend(ordinary.published);

        // A child that enabled signing after ordinary retirement can still govern its two
        // local bindings. Signing remains bound to the same implementation and storage.
        let signing = activate(
            additions::MLDSA87_TRANSACTION_KEYS.module,
            &ordinary.selection,
            &published,
        );
        let mut signed_definitions = published.clone();
        signed_definitions.extend(signing.published);
        let signed_child = activate(MODULE, &signing.selection, &signed_definitions);
        assert_eq!(
            signed_child.selection.services_profile,
            signing.selection.services_profile
        );
        assert_eq!(
            signed_child.selection.installed_storage,
            signing.selection.installed_storage
        );
        assert_eq!(
            signed_child.selection.bindings.len(),
            signing.selection.bindings.len()
        );
        for (before, after) in signing
            .selection
            .bindings
            .iter()
            .zip(&signed_child.selection.bindings)
        {
            if owner(&before.wire_id).is_some() {
                assert_eq!(
                    (&after.wire_id, after.interface),
                    (&before.wire_id, before.interface)
                );
                assert_ne!(after.implementation, before.implementation);
                assert_eq!(catalog.native_module(&after.implementation), Some(MODULE));
            } else {
                assert_eq!(after, before);
            }
        }
        let rebound = activate(MODULE, &ordinary.selection, &published);
        assert_eq!(rebound.selection, scoped.selection);
        published.extend(rebound.published);
        assert!(
            catalog
                .activation(MODULE, &rebound.selection, &published, network, 7, [8; 32])
                .is_err()
        );
    }
}
