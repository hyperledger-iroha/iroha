//! The governed module that keeps Kaigi calls in typed tables (`specs/kaigi_sessions.md`).
//!
//! The addition answers all nine Kaigi instructions of its predecessor and adds six. Its handlers
//! keep the rules of the first module for a call that is still in domain metadata, so a root can
//! select it while calls are open. Those calls end under the rules they started with.

use super::*;
use additions::KAIGI_SESSIONS;

fn failure(reason: &'static str) -> CatalogError {
    CatalogError::Addition {
        module: KAIGI_SESSIONS.module.into(),
        reason: reason.into(),
    }
}

impl ReleaseCatalog {
    /// Compose the addition over every native bundle that answers the nine Kaigi instructions.
    ///
    /// Each composition keeps its predecessor's interfaces, events, services and access
    /// declarations. It adds the six new interfaces and the four tables. It runs before and after
    /// the service compositions, so both activation orders reach the same implementation.
    pub(super) fn compile_kaigi_sessions(&mut self) -> Result<(), CatalogError> {
        let Some(base) = self
            .additions
            .iter()
            .find(|addition| addition.module == KAIGI_SESSIONS.module)
            .cloned()
        else {
            return Ok(());
        };
        let Some(DefinitionDescriptorV1::Implementation(declared)) =
            self.definitions.get(&base.implementation)
        else {
            return Err(failure("the Kaigi session implementation is absent"));
        };
        let code = declared.code.clone();
        let predecessors: Vec<_> = self
            .definitions
            .keys()
            .filter(|id| {
                !self.kaigi_session_compositions.contains_key(*id)
                    && matches!(
                        self.native_module(id),
                        Some(BASELINE_MODULE | LIFECYCLE_MODULE | "iroha.ironwood.v1")
                    )
            })
            .copied()
            .collect();
        for id in predecessors {
            let Some(DefinitionDescriptorV1::Implementation(owner)) = self.definitions.get(&id)
            else {
                continue;
            };
            let EntrypointV1::Instructions(interfaces) = &owner.entrypoint else {
                continue;
            };
            let mut successor = owner.clone();
            let mut addition = base.clone();
            addition.rebinds.clear();
            for interface in interfaces {
                if let Some(DefinitionDescriptorV1::Interface(value)) =
                    self.definitions.get(interface)
                    && let Some(&wire) = KAIGI_SESSIONS
                        .rebinds
                        .iter()
                        .find(|wire| **wire == value.wire_id)
                {
                    addition.rebinds.insert(wire, *interface);
                }
            }
            if addition.rebinds.len() != KAIGI_SESSIONS.rebinds.len() {
                continue;
            }
            // A bundle can publish its own event descriptor. The new instructions emit the same
            // events as the ones they join.
            for interface in addition.interfaces.values_mut() {
                let Some(DefinitionDescriptorV1::Interface(mut descriptor)) =
                    self.definitions.get(interface).cloned()
                else {
                    return Err(failure("a Kaigi session interface is absent"));
                };
                if descriptor.events != successor.events {
                    descriptor.events.clone_from(&successor.events);
                    *interface = self.publish(DefinitionDescriptorV1::Interface(descriptor))?;
                }
            }
            successor.entrypoint = EntrypointV1::Instructions(sorted(
                addition
                    .rebinds
                    .values()
                    .chain(addition.interfaces.values())
                    .copied()
                    .collect(),
            ));
            successor
                .invokes
                .extend(addition.interfaces.values().copied());
            successor.invokes = sorted(core::mem::take(&mut successor.invokes));
            successor.code = code.clone();
            for touched in [
                &mut successor.reads,
                &mut successor.writes,
                &mut successor.scans,
            ] {
                touched.extend(addition.storage.values().copied());
                *touched = sorted(core::mem::take(touched));
            }
            addition.implementation =
                self.publish(DefinitionDescriptorV1::Implementation(successor))?;
            self.kaigi_session_compositions.insert(id, addition);
        }
        Ok(())
    }

    /// The composition for the bundle that answers all nine Kaigi instructions of `current`.
    pub(super) fn kaigi_sessions_for(
        &self,
        current: &RootSelectionV1,
    ) -> Result<&AdditionDefinitions, CatalogError> {
        let owner = current
            .bindings
            .iter()
            .find(|binding| binding.wire_id == KAIGI_SESSIONS.rebinds[0])
            .ok_or_else(|| failure("missing Kaigi predecessor"))?
            .implementation;
        let addition = self
            .kaigi_session_compositions
            .get(&owner)
            .ok_or_else(|| failure("unsupported or already selected Kaigi owner"))?;
        if !addition.rebinds.iter().all(|(wire, interface)| {
            current.bindings.iter().any(|binding| {
                binding.wire_id == *wire
                    && binding.interface == *interface
                    && binding.implementation == owner
            })
        }) {
            return Err(failure("the Kaigi bindings have different owners"));
        }
        Ok(addition)
    }
}

/// Whether `selection` keeps new Kaigi calls in the typed tables.
///
/// The answer covers the whole addition: one implementation of the module must answer all fifteen
/// instructions, and all four tables must be installed.
///
/// # Errors
/// Refuses a selection that contains only a part of the addition.
pub fn kaigi_sessions_enabled(selection: &RootSelectionV1) -> Result<bool, CatalogError> {
    let catalog = super::super::release_catalog()?;
    if !catalog
        .additions
        .iter()
        .any(|addition| addition.module == KAIGI_SESSIONS.module)
    {
        return Ok(false);
    }
    let owner = |wire: &str| {
        selection
            .bindings
            .binary_search_by(|binding| binding.wire_id.as_str().cmp(wire))
            .ok()
            .map(|index| selection.bindings[index].implementation)
            .filter(|id| catalog.native_module(id) == Some(KAIGI_SESSIONS.module))
    };
    let wires = || {
        KAIGI_SESSIONS
            .rebinds
            .iter()
            .chain(KAIGI_SESSIONS.instructions)
    };
    let installed = KAIGI_SESSIONS
        .storage
        .iter()
        .filter(|storage| {
            catalog
                .world_storage
                .get(storage.field())
                .is_some_and(|id| selection.installed_storage.binary_search(id).is_ok())
        })
        .count();
    let selected = owner(KAIGI_SESSIONS.rebinds[0]);
    if selected.is_none() && installed == 0 && wires().all(|wire| owner(wire).is_none()) {
        return Ok(false);
    }
    if selected.is_none()
        || installed != KAIGI_SESSIONS.storage.len()
        || wires().any(|wire| owner(wire) != selected)
    {
        return Err(failure("the root selects only a part of the Kaigi module"));
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_addition_composes_over_the_baseline_and_only_as_a_whole() {
        let catalog = super::super::super::release_catalog().expect("release catalog");
        let baseline = catalog.baseline.clone();
        assert!(!kaigi_sessions_enabled(&baseline).expect("baseline"));
        let addition = catalog.kaigi_sessions_for(&baseline).expect("composition");
        assert_eq!(addition.rebinds.len(), 9);
        assert_eq!(addition.interfaces.len(), 6);
        assert_eq!(addition.storage.len(), 4);
        let DefinitionDescriptorV1::Implementation(implementation) =
            &catalog.definitions[&addition.implementation]
        else {
            panic!("the composition publishes an implementation");
        };
        for storage in addition.storage.values() {
            for touched in [
                &implementation.reads,
                &implementation.writes,
                &implementation.scans,
            ] {
                assert!(touched.binary_search(storage).is_ok());
            }
        }

        // Install the tables without their handlers: a node must refuse the root, not guess.
        let mut partial = baseline.clone();
        partial
            .installed_storage
            .extend(addition.storage.values().copied());
        partial.installed_storage = sorted(partial.installed_storage);
        assert!(kaigi_sessions_enabled(&partial).is_err());

        let mut mixed = baseline;
        mixed
            .bindings
            .iter_mut()
            .find(|binding| binding.wire_id == KAIGI_SESSIONS.rebinds[3])
            .expect("a Kaigi binding")
            .implementation = addition.implementation;
        assert!(catalog.kaigi_sessions_for(&mixed).is_err());
        assert!(kaigi_sessions_enabled(&mixed).is_err());
    }
}
