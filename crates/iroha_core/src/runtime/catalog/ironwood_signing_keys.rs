//! The signing-key handler for the combined Ironwood, Time and Parliament family.
//! Only its dependencies change. The wire payload, code and both tables stay fixed.

use super::*;

impl ReleaseCatalog {
    /// Compile the standalone handler against the new native bundle's event, storage,
    /// interfaces and services. The original ordered and standalone owners stay published.
    pub(super) fn compile_ironwood_signing_keys(&mut self) -> Result<(), CatalogError> {
        let Some((_, mut keys)) = self
            .signing_key_compositions
            .get(&self.baseline.services_profile)
            .cloned()
        else {
            return Ok(());
        };
        if self.parliament_anonymous_compositions.is_empty() {
            return Ok(());
        }
        let missing = || CatalogError::Addition {
            module: additions::ACCOUNT_SIGNING_KEYS.module.into(),
            reason: "missing combined Time, Ironwood and Parliament signing-key dependency".into(),
        };
        let ironwood = self
            .ironwood
            .as_ref()
            .ok_or_else(missing)?
            .selection
            .clone();
        let time = self.lifecycle_successor(&ironwood)?;
        let parliament = self
            .parliament_anonymous_compositions
            .get(&time.services_profile)
            .ok_or_else(missing)?;
        let native = time.bindings.first().ok_or_else(missing)?.implementation;
        let projected = parliament.replacements.get(&native).ok_or_else(missing)?;
        let Some(DefinitionDescriptorV1::Implementation(mut owner)) =
            self.definitions.get(projected).cloned()
        else {
            return Err(missing());
        };
        let Some(DefinitionDescriptorV1::Implementation(original)) =
            self.definitions.get(&keys.implementation)
        else {
            return Err(missing());
        };
        let mut storage = time.installed_storage;
        storage.extend(parliament.addition.storage.values().copied());
        storage.sort_unstable();
        let profile = parliament.services;
        owner.code = original.code.clone();
        for id in keys.interfaces.values_mut() {
            let Some(DefinitionDescriptorV1::Interface(mut interface)) =
                self.definitions.get(id).cloned()
            else {
                return Err(missing());
            };
            interface.events = owner.events.clone();
            *id = self.publish(DefinitionDescriptorV1::Interface(interface))?;
        }
        owner.entrypoint =
            EntrypointV1::Instructions(sorted(keys.interfaces.values().copied().collect()));
        for touched in [&mut owner.reads, &mut owner.writes, &mut owner.scans] {
            declare(touched, keys.storage.values().copied());
        }
        declare(&mut owner.invokes, keys.interfaces.values().copied());
        keys.implementation = self.publish(DefinitionDescriptorV1::Implementation(owner))?;
        self.signing_key_compositions
            .insert(profile, (storage, keys));
        Ok(())
    }

    /// Compact lifecycle witnesses may include the signing-key wire only under its
    /// exact compiled owner, with the matching event interface and both tables.
    pub(super) fn supports_signing_key_binding(&self, selection: &RootSelectionV1) -> bool {
        let [wire] = additions::ACCOUNT_SIGNING_KEYS.instructions else {
            return false;
        };
        let mut bindings = selection.bindings.iter().filter(|b| b.wire_id == *wire);
        let Some(binding) = bindings.next() else {
            return true;
        };
        let Some((_, keys)) = self
            .signing_key_compositions
            .get(&selection.services_profile)
        else {
            return false;
        };
        bindings.next().is_none()
            && binding.implementation == keys.implementation
            && keys.interfaces.get(wire) == Some(&binding.interface)
            && [binding.interface, binding.implementation]
                .iter()
                .all(|id| selection.active.binary_search(id).is_ok())
            && keys
                .storage
                .values()
                .all(|id| selection.installed_storage.binary_search(id).is_ok())
            && self.supports_signing_key_rebinds(selection)
    }

    /// Authenticate the optional groups against the exact native bundle of
    /// the signing-key profile. The public ballots have the same interfaces under
    /// both custody policies, so their implementation identity is essential.
    fn supports_signing_key_rebinds(&self, selection: &RootSelectionV1) -> bool {
        let Some(owners) = iroha_data_model::runtime::lifecycle_binding_owners(selection) else {
            return false;
        };
        let active = |id: &DefinitionId| selection.active.binary_search(id).is_ok();
        let binding = |wire: &str| {
            selection
                .bindings
                .binary_search_by(|b| b.wire_id.as_str().cmp(wire))
                .ok()
                .map(|index| &selection.bindings[index])
        };
        let matches = |compiled: Option<&AdditionDefinitions>, selected: Option<DefinitionId>| {
            let Some(group) = compiled else {
                return false;
            };
            let enabled = selected.is_some();
            let owner = selected.unwrap_or(owners.lifecycle);
            let exact = |wire: &str, interface: &DefinitionId| {
                active(interface)
                    && binding(wire)
                        .is_some_and(|b| b.interface == *interface && b.implementation == owner)
            };
            selected.is_none_or(|id| id == group.implementation)
                && active(&group.implementation) == enabled
                && group.rebinds.iter().all(|(wire, id)| exact(wire, id))
                && group.interfaces.iter().all(|(wire, id)| {
                    if enabled {
                        exact(wire, id)
                    } else {
                        binding(wire).is_none() && !active(id)
                    }
                })
                && group
                    .storage
                    .values()
                    .all(|id| selection.installed_storage.binary_search(id).is_ok() == enabled)
        };
        matches(
            self.restricted_read_compositions.get(&owners.lifecycle),
            owners.restricted_read,
        ) && matches(
            self.citizen_referendum_compositions.get(&(
                additions::CITIZEN_REFERENDA_KEYLESS.module,
                owners.lifecycle,
            )),
            owners.citizen_referenda,
        ) && matches(
            self.single_rebinds.get(&(
                match owners
                    .application_polls
                    .and_then(|id| self.native_module(&id))
                {
                    Some(module) if module == additions::MLDSA_APPLICATION_POLLS.module => {
                        additions::MLDSA_APPLICATION_POLLS.module
                    }
                    Some(module) if module == additions::MLDSA_THRESHOLD_POLLS.module => {
                        additions::MLDSA_THRESHOLD_POLLS.module
                    }
                    _ => additions::APPLICATION_POLLS.module,
                },
                owners.lifecycle,
            )),
            owners.application_polls,
        )
    }
}
