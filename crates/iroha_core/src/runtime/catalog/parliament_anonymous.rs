//! The anonymous Parliament family composed with the native bundle a root selects.
//!
//! The family is independent of every other addition. Its implementation touches what the
//! selected native bundle touches plus the family's four tables, emits and checks what that
//! bundle emits and checks, invokes what it invokes plus the family's interfaces, and runs under
//! its services. Composed with the baseline bundle this is exactly the family as compiled against
//! the baseline. Composed with a compiled successor bundle (the trigger lifecycle, Ironwood, or
//! Ironwood with the trigger lifecycle, which Taira's Time and Ironwood activation selected) it
//! closes on that successor instead, whatever kernel, commitment profile or host profile the root
//! selects beside it.
//!
//! The selected bundle is the implementation the root binds `iroha.grant` to, as for the
//! restricted-read successor. Unknown bundles fail closed.

use super::*;

/// The baseline wire whose implementation is a root's native bundle.
const BUNDLE_WIRE: &str = "iroha.grant";

fn failure(reason: impl Into<String>) -> CatalogError {
    CatalogError::Addition {
        module: additions::PARLIAMENT_ANONYMOUS.module.into(),
        reason: reason.into(),
    }
}

/// The native bundle `selection` binds `iroha.grant` to.
fn selected_bundle(selection: &RootSelectionV1) -> Result<DefinitionId, CatalogError> {
    selection
        .bindings
        .iter()
        .find(|binding| binding.wire_id == BUNDLE_WIRE)
        .map(|binding| binding.implementation)
        .ok_or_else(|| failure("the root binds no native bundle to iroha.grant"))
}

impl ReleaseCatalog {
    /// Compile the family for the native bundle of every compiled predecessor family: the
    /// baseline, the trigger lifecycle, Ironwood and Ironwood with the trigger lifecycle.
    pub(super) fn compile_parliament_anonymous(&mut self) -> Result<(), CatalogError> {
        let Some(base) = self
            .additions
            .iter()
            .find(|addition| addition.module == additions::PARLIAMENT_ANONYMOUS.module)
            .cloned()
        else {
            return Ok(());
        };
        let mut selections = vec![self.baseline.clone(), self.lifecycle.clone()];
        if let Some(ironwood) = &self.ironwood {
            let selection = ironwood.selection.clone();
            selections.push(self.lifecycle_successor(&selection)?);
            selections.push(selection);
        }
        for selection in selections {
            let bundle = selected_bundle(&selection)?;
            if self.parliament_anonymous_compositions.contains_key(&bundle) {
                continue;
            }
            let composition = self.compose_parliament_anonymous(&base, bundle)?;
            self.parliament_anonymous_compositions
                .insert(bundle, composition);
        }
        Ok(())
    }

    /// Publish the family composed with the compiled native `bundle`.
    fn compose_parliament_anonymous(
        &mut self,
        base: &AdditionDefinitions,
        bundle: DefinitionId,
    ) -> Result<AdditionDefinitions, CatalogError> {
        let Some(DefinitionDescriptorV1::Implementation(bundle)) =
            self.definitions.get(&bundle).cloned()
        else {
            return Err(failure(
                "the selected native bundle is not a compiled implementation",
            ));
        };
        let mut interfaces = BTreeMap::new();
        for (wire, id) in &base.interfaces {
            let Some(DefinitionDescriptorV1::Interface(mut interface)) =
                self.definitions.get(id).cloned()
            else {
                return Err(failure("a family interface is not compiled"));
            };
            interface.events.clone_from(&bundle.events);
            interfaces.insert(
                *wire,
                self.publish(DefinitionDescriptorV1::Interface(interface))?,
            );
        }
        let Some(DefinitionDescriptorV1::Implementation(mut implementation)) =
            self.definitions.get(&base.implementation).cloned()
        else {
            return Err(failure("the family implementation is not compiled"));
        };
        let tables: Vec<DefinitionId> = base.storage.values().copied().collect();
        let with_tables =
            |touched: &[DefinitionId]| sorted(touched.iter().chain(&tables).copied().collect());
        implementation.entrypoint =
            EntrypointV1::Instructions(sorted(interfaces.values().copied().collect()));
        implementation.reads = with_tables(&bundle.reads);
        implementation.writes = with_tables(&bundle.writes);
        implementation.scans = with_tables(&bundle.scans);
        implementation.events = bundle.events;
        implementation.permissions = bundle.permissions;
        implementation.parameters = bundle.parameters;
        implementation.invokes = sorted(
            bundle
                .invokes
                .into_iter()
                .chain(interfaces.values().copied())
                .collect(),
        );
        implementation.services_profile = bundle.services_profile;
        let implementation =
            self.publish(DefinitionDescriptorV1::Implementation(implementation))?;
        Ok(AdditionDefinitions {
            module: base.module,
            implementation,
            interfaces,
            rebinds: BTreeMap::new(),
            storage: base.storage.clone(),
            kernel: None,
        })
    }

    /// The family composed with the native bundle `current` selects.
    ///
    /// # Errors
    /// `current` binds no native bundle, or no composition is compiled for the one it binds.
    pub(super) fn parliament_anonymous_for(
        &self,
        current: &RootSelectionV1,
    ) -> Result<AdditionDefinitions, CatalogError> {
        let bundle = selected_bundle(current)?;
        self.parliament_anonymous_compositions
            .get(&bundle)
            .cloned()
            .ok_or_else(|| {
                failure(
                    "no compiled composition for the native bundle this root selects (the \
                     baseline, trigger lifecycle, Ironwood and Ironwood with the trigger \
                     lifecycle bundles are compiled)",
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::release_catalog;

    #[test]
    fn the_baseline_composition_is_the_family_compiled_against_the_baseline() {
        let catalog = release_catalog().unwrap();
        let family = catalog
            .additions
            .iter()
            .find(|addition| addition.module == additions::PARLIAMENT_ANONYMOUS.module)
            .unwrap();
        assert_eq!(
            &catalog.parliament_anonymous_for(&catalog.baseline).unwrap(),
            family
        );
    }

    #[test]
    fn every_compiled_predecessor_family_activates_the_family_closed() {
        let catalog = release_catalog().unwrap();
        let mut builder = catalog.clone();
        let ironwood = catalog.ironwood.as_ref().unwrap().selection.clone();
        let predecessors = [
            catalog.baseline.clone(),
            catalog.lifecycle.clone(),
            builder.lifecycle_successor(&ironwood).unwrap(),
            ironwood,
        ];
        let network = iroha_data_model::NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::prehashed([0x47; 32])),
        );
        for predecessor in predecessors {
            let change = catalog
                .activation(
                    additions::PARLIAMENT_ANONYMOUS.module,
                    &predecessor,
                    &catalog.definitions,
                    network,
                    10,
                    [0x48; 32],
                )
                .unwrap();
            let applied = change.apply(&predecessor, &catalog.definitions).unwrap();
            let successor = applied.selection;
            successor.check_closure(&catalog.definitions).unwrap();
            assert_eq!(catalog.unsupported(&successor), None);
            assert_eq!(successor.services_profile, predecessor.services_profile);
            assert_eq!(successor.kernel, predecessor.kernel);
            let family = catalog.parliament_anonymous_for(&predecessor).unwrap();
            assert!(successor.active.contains(&family.implementation));
            assert_eq!(
                catalog.native_module(&family.implementation),
                Some(additions::PARLIAMENT_ANONYMOUS.module)
            );
            assert!(crate::runtime::parliament_anonymous_installed(&successor).unwrap());
        }
    }

    #[test]
    fn an_uncompiled_bundle_fails_closed() {
        let catalog = release_catalog().unwrap();
        let mut foreign = catalog.baseline.clone();
        for binding in &mut foreign.bindings {
            binding.implementation = DefinitionId([0x49; 32]);
        }
        assert!(catalog.parliament_anonymous_for(&foreign).is_err());
        foreign
            .bindings
            .retain(|binding| binding.wire_id != BUNDLE_WIRE);
        assert!(catalog.parliament_anonymous_for(&foreign).is_err());
    }
}
