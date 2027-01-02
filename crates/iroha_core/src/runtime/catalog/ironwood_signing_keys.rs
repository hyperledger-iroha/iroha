//! The signing-key handlers for Ironwood and for the combined Ironwood, Time and Parliament
//! family. Only their dependencies change. The wire payload, code and both tables stay fixed.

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
        let projected = *projected;
        let mut storage = time.installed_storage;
        storage.extend(parliament.addition.storage.values().copied());
        storage.sort_unstable();
        let profile = parliament.services;
        self.publish_signing_key_owner(projected, &mut keys)?;
        self.signing_key_compositions
            .insert(profile, (storage, keys));
        Ok(())
    }

    /// Compile the standalone handler for a root on the plain Ironwood selection. It must exist
    /// before the services additions, which project every native owner of a profile: a root
    /// founded with both can then still adopt Parliament.
    pub(super) fn compile_plain_ironwood_signing_keys(&mut self) -> Result<(), CatalogError> {
        let Some((_, mut keys)) = self
            .signing_key_compositions
            .get(&self.baseline.services_profile)
            .cloned()
        else {
            return Ok(());
        };
        let Some(ironwood) = &self.ironwood else {
            return Ok(());
        };
        let selection = ironwood.selection.clone();
        let native = selection
            .bindings
            .first()
            .ok_or_else(|| CatalogError::Addition {
                module: additions::ACCOUNT_SIGNING_KEYS.module.into(),
                reason: "missing Ironwood native bundle".into(),
            })?
            .implementation;
        self.publish_signing_key_owner(native, &mut keys)?;
        self.signing_key_compositions.insert(
            selection.services_profile,
            (selection.installed_storage, keys),
        );
        Ok(())
    }

    /// Publish the handler of `keys` with the services, events, storage and interfaces of the
    /// native bundle `native`, and let `keys` name it.
    fn publish_signing_key_owner(
        &mut self,
        native: DefinitionId,
        keys: &mut AdditionDefinitions,
    ) -> Result<(), CatalogError> {
        let missing = || CatalogError::Addition {
            module: additions::ACCOUNT_SIGNING_KEYS.module.into(),
            reason: "missing native signing-key dependency".into(),
        };
        let Some(DefinitionDescriptorV1::Implementation(mut owner)) =
            self.definitions.get(&native).cloned()
        else {
            return Err(missing());
        };
        let Some(DefinitionDescriptorV1::Implementation(original)) =
            self.definitions.get(&keys.implementation)
        else {
            return Err(missing());
        };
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
        // The poll policies own the same wire. Authenticate the selected implementation
        // against this exact lifecycle bundle and exclude an extra active poll owner.
        let polls = [
            additions::APPLICATION_POLLS,
            additions::MLDSA_APPLICATION_POLLS,
            additions::MLDSA_THRESHOLD_POLLS,
        ]
        .map(|policy| self.single_rebinds.get(&(policy.module, owners.lifecycle)));
        let selected_poll = match owners.application_polls {
            None => 0,
            Some(id) => {
                let Some(index) = polls
                    .iter()
                    .position(|group| group.is_some_and(|group| group.implementation == id))
                else {
                    return false;
                };
                index
            }
        };
        if polls.iter().enumerate().any(|(index, group)| {
            index != selected_poll && group.is_some_and(|group| active(&group.implementation))
        }) {
            return false;
        }
        matches(
            self.restricted_read_compositions.get(&owners.lifecycle),
            owners.restricted_read,
        ) && matches(
            self.citizen_referendum_compositions.get(&(
                additions::CITIZEN_REFERENDA_KEYLESS.module,
                owners.lifecycle,
            )),
            owners.citizen_referenda,
        ) && matches(polls[selected_poll], owners.application_polls)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The signing keys and the poll policy of the recipe that Taira signs, on the Ironwood
    /// lifecycle with Parliament and without the SCCP modules: a selection with SCCP has no compact
    /// lifecycle witness. Another poll owner is refused even while no wire names it, and so is the
    /// selected one without its binding.
    #[test]
    fn signing_keys_refuse_a_second_poll_owner_beside_the_poll_policy_of_taira() {
        let catalog = release_catalog().unwrap();
        let marker =
            sccp_testnets_private_payments_mldsa_polls_tokens_genesis_parameter_v1().unwrap();
        let taira = &catalog.global_foundation(marker.id()).unwrap().selection;
        assert!(iroha_data_model::runtime::lifecycle_binding_owners(taira).is_none());
        assert!(!catalog.supports_signing_key_binding(taira));

        let network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0; 32])),
        );
        let ironwood = &catalog.ironwood.as_ref().unwrap().selection;
        let time = catalog.clone().lifecycle_successor(ironwood).unwrap();
        let signed = &[
            additions::PARLIAMENT_ANONYMOUS.module,
            additions::ACCOUNT_SIGNING_KEYS.module,
            additions::MLDSA_THRESHOLD_POLLS.module,
        ]
        .into_iter()
        .fold(time, |selection, module| {
            catalog
                .activation(
                    module,
                    &selection,
                    &catalog.definitions,
                    network,
                    2,
                    [1; 32],
                )
                .unwrap()
                .apply(&selection, &catalog.definitions)
                .unwrap()
                .selection
        });
        assert!(catalog.supports_signing_key_binding(signed));
        let [wire] = additions::ACCOUNT_SIGNING_KEYS.instructions else {
            unreachable!("one signing-key instruction");
        };
        // In both selections the same modules answer the two wires.
        for (wire, module) in [
            (*wire, additions::ACCOUNT_SIGNING_KEYS.module),
            (
                additions::MLDSA_THRESHOLD_POLLS.rebinds[0],
                additions::MLDSA_THRESHOLD_POLLS.module,
            ),
        ] {
            for root in [signed, taira] {
                let found = root.bindings.iter().find(|b| b.wire_id == wire);
                let owner = found.expect("a bound wire").implementation;
                assert_eq!(catalog.native_module(&owner), Some(module), "{wire}");
            }
        }

        let owners = iroha_data_model::runtime::lifecycle_binding_owners(signed).unwrap();
        let selected = owners.application_polls.unwrap();
        let mut others = 0;
        for policy in [
            additions::APPLICATION_POLLS,
            additions::MLDSA_APPLICATION_POLLS,
            additions::MLDSA_THRESHOLD_POLLS,
        ] {
            let owner = catalog.single_rebinds[&(policy.module, owners.lifecycle)].implementation;
            assert_eq!(
                owner == selected,
                policy.module == additions::MLDSA_THRESHOLD_POLLS.module
            );
            if owner == selected {
                continue;
            }
            others += 1;
            let mut extra = signed.clone();
            extra.active.push(owner);
            extra.active.sort_unstable();
            assert!(!catalog.supports_signing_key_binding(&extra));
        }
        assert_eq!(others, 2);

        let at = signed
            .bindings
            .iter()
            .position(|b| b.implementation == selected)
            .unwrap();
        let mut unbound = signed.clone();
        unbound.bindings[at].implementation = owners.lifecycle;
        assert!(!catalog.supports_signing_key_binding(&unbound));
    }
}
