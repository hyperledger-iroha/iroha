//! Governed AXT receipt capture for a keyed root's existing native implementations.

use super::*;
use iroha_data_model::runtime::axt_source_receipts as receipts;

impl ReleaseCatalog {
    /// A source receipt is produced by Network execution. It introduces no
    /// instruction binding, account authority or storage installation.
    pub(super) fn compile_axt_source_receipts(&mut self) -> Result<(), CatalogError> {
        self.axt_receipt_compositions = self.compose_service_profiles(
            receipts::MODULE,
            ServiceEntryV1 {
                name: receipts::SERVICE.into(),
                reference_closure: iroha_crypto::Hash::new(receipts::SERVICE_CLOSURE).into(),
            },
            None,
        )?;
        Ok(())
    }

    /// Determine whether this compiled profile captures AXT source receipts.
    ///
    /// # Errors
    /// The profile is unknown or incompatible with the selected commitment.
    pub fn axt_source_receipts_enabled(
        &self,
        selection: &RootSelectionV1,
    ) -> Result<bool, CatalogError> {
        receipts::selected(selection, &self.definitions)
            .map_err(|_| CatalogError::UnsupportedServices(selection.services_profile))
    }

    pub(super) fn draft_axt_source_receipts(
        &self,
        current: &RootSelectionV1,
        published: &impl DefinitionLookup,
        network: NetworkId,
        effective_height: u64,
        qualification: [u8; 32],
    ) -> Result<ChangeSetV1, CatalogError> {
        if !crate::runtime::keyed_state::selected(current) {
            return Err(CatalogError::Addition {
                module: receipts::MODULE.into(),
                reason: "source receipts require keyed State".into(),
            });
        }
        let projection = self
            .axt_receipt_compositions
            .get(&current.services_profile)
            .ok_or_else(|| CatalogError::Addition {
                module: receipts::MODULE.into(),
                reason: "no AXT source receipt successor for the selected services".into(),
            })?;
        self.draft_service_change(
            service_addition::ServiceChange {
                module: receipts::MODULE,
                services: projection.services,
                replacements: &projection.replacements,
                active: &[],
                addition: None,
            },
            current,
            published,
            network,
            effective_height,
            qualification,
            &[],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network() -> NetworkId {
        NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([9; 32]),
        ))
    }

    #[test]
    fn operator_can_draft_source_receipts_only_after_selecting_keyed_state() {
        use crate::{
            runtime,
            state::{World, WorldReadOnly as _},
        };
        let modules = runtime::draftable_modules().unwrap();
        assert_eq!(
            modules
                .iter()
                .filter(|&&module| module == receipts::MODULE)
                .count(),
            1
        );
        let mut world = World::new();
        let draft = |world: &World| {
            runtime::draft_addition(&world.view(), network(), receipts::MODULE, 5, [0x83; 32])
        };
        assert!(draft(&world).is_err());
        runtime::keyed_state::install_for_test(&mut world);
        let change = draft(&world).unwrap();
        let view = world.view();
        let current = view.runtime_selection();
        let published = runtime::change_set::PublishedDefinitions(view.runtime_definitions());
        let next = change.apply(current, &published).unwrap().selection;
        assert_eq!(change.root, RootScopeV1::Universal);
        assert_eq!(change.network, network());
        assert!(!receipts::selected(current, &published).unwrap());
        assert!(
            release_catalog()
                .unwrap()
                .axt_source_receipts_enabled(&next)
                .unwrap()
        );
    }

    #[test]
    fn axt_source_receipts_require_a_governed_keyed_selection() {
        let catalog = release_catalog().unwrap();
        let known = &catalog.definitions;
        let draft = |current: &RootSelectionV1| {
            catalog.activation(receipts::MODULE, current, known, network(), 50, [1; 32])
        };
        assert!(draft(&catalog.baseline).is_err());
        let foundation = catalog.keyed_genesis_foundation().unwrap();
        let current = &foundation.selection;
        assert!(!catalog.axt_source_receipts_enabled(current).unwrap());
        let published = GenesisDefinitionLookup {
            catalog,
            ids: &foundation.definition_ids,
        };
        let change = catalog
            .activation(
                receipts::MODULE,
                current,
                &published,
                network(),
                50,
                [1; 32],
            )
            .unwrap();
        assert!(!change.publish.is_empty());
        let mut next = change.apply(current, &published).unwrap().selection;
        assert!(catalog.axt_source_receipts_enabled(&next).unwrap());
        assert!(draft(&next).is_err());
        assert_eq!(next.installed_storage, current.installed_storage);
        assert_eq!(next.commitment_profile, current.commitment_profile);
        assert_eq!(next.kernel, current.kernel);
        assert_eq!(catalog.unsupported(&next), None);
        next.commitment_profile = catalog.baseline.commitment_profile;
        assert!(next.check_closure(known).is_err());
        assert!(catalog.axt_source_receipts_enabled(&next).is_err());
        assert_eq!(catalog.unsupported(&next), Some(next.services_profile));
    }

    #[test]
    fn axt_source_receipts_preserve_native_amx_and_existing_service_bindings() {
        let catalog = release_catalog().unwrap();
        let known = &catalog.definitions;
        let activate = |current: &RootSelectionV1, module| {
            catalog
                .activation(module, current, known, network(), 50, [2; 32])
                .unwrap()
                .apply(current, known)
                .unwrap()
                .selection
        };
        let foundation = &catalog.keyed_genesis_foundation().unwrap().selection;
        let amx = activate(foundation, additions::NATIVE_AMX_CAPTURE.module);
        let lifecycle = activate(&amx, additions::RUNTIME_LIFECYCLE.module);
        let c10 = activate(&lifecycle, additions::IVM_C10.module);
        for prior in [&amx, &lifecycle, &c10] {
            let next = activate(prior, receipts::MODULE);
            assert_eq!(catalog.unsupported(&next), None);
            assert!(catalog.axt_source_receipts_enabled(&next).unwrap());
            assert!(crate::runtime::native_amx_capture::enabled(&next).unwrap());
            assert!(catalog.supports_lifecycle_bindings(&next));
            assert_eq!(next.bindings.len(), prior.bindings.len());
            for (old, new) in prior.bindings.iter().zip(&next.bindings) {
                assert_eq!(old.wire_id, new.wire_id);
                assert_eq!(old.interface, new.interface);
                assert_eq!(
                    catalog.native_module(&old.implementation),
                    catalog.native_module(&new.implementation)
                );
                assert_ne!(old.implementation, new.implementation);
            }
        }
    }
}
