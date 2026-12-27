//! Immutable services-profile compositions for native AMX decision and settlement custody.

use super::*;
use iroha_data_model::runtime::native_amx::{SERVICE, SERVICE_CLOSURE};

fn failure(reason: impl Into<String>) -> CatalogError {
    CatalogError::Addition {
        module: additions::NATIVE_AMX_CAPTURE.module.into(),
        reason: reason.into(),
    }
}

impl ReleaseCatalog {
    /// Compile every currently supported native service family before publishing migrations.
    pub(super) fn compile_native_amx_capture(&mut self) -> Result<(), CatalogError> {
        let compositions = self.compose_service_addition(
            additions::NATIVE_AMX_CAPTURE.module,
            ServiceEntryV1 {
                name: SERVICE.into(),
                reference_closure: iroha_crypto::Hash::new(SERVICE_CLOSURE).into(),
            },
            None,
            true,
        )?;
        // Grant and revoke keep their exact paired owners when AMX is
        // installed first, including on an independently governed child.
        let mut restricted_reads = BTreeMap::new();
        for composition in compositions.values() {
            for (before, addition) in &self.restricted_read_compositions {
                let Some(&after) = composition.replacements.get(before) else {
                    continue;
                };
                let mut successor = addition.clone();
                successor.implementation = *composition
                    .replacements
                    .get(&addition.implementation)
                    .ok_or_else(|| failure("missing AMX-bound restricted-read successor"))?;
                restricted_reads.insert(after, successor);
            }
        }
        self.restricted_read_compositions.extend(restricted_reads);
        self.native_amx_capture_compositions = compositions;
        Ok(())
    }

    /// Draft an ordinary governed transition to the compiled AMX service, preserving the
    /// current root's other selections. Existing unresolved decisions and Yes custody must be drained at activation.
    pub(super) fn draft_native_amx_capture(
        &self,
        current: &RootSelectionV1,
        published: &impl DefinitionLookup,
        network: NetworkId,
        effective_height: u64,
        qualification: [u8; 32],
    ) -> Result<ChangeSetV1, CatalogError> {
        let composition = self
            .native_amx_capture_compositions
            .get(&current.services_profile)
            .ok_or_else(|| failure("no compiled native-AMX successor for this profile"))?;
        self.draft_service_addition(
            composition,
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
    fn select(catalog: &ReleaseCatalog, before: &RootSelectionV1, module: &str) -> RootSelectionV1 {
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([9; 32]),
        ));
        catalog
            .activation(module, before, &catalog.definitions, network, 50, [1; 32])
            .unwrap()
            .apply(before, &catalog.definitions)
            .unwrap()
            .selection
    }
    #[test]
    fn native_capture_checks_follow_the_selected_profile_after_warming() {
        use crate::runtime::{native_amx_capture, native_escrow_capture, native_game_capture};

        type Enabled = fn(&RootSelectionV1) -> Result<bool, String>;
        let checks: [(&str, Enabled); 3] = [
            (
                additions::NATIVE_AMX_CAPTURE.module,
                native_amx_capture::enabled,
            ),
            (
                additions::NATIVE_GAME_CAPTURE.module,
                native_game_capture::enabled,
            ),
            (
                additions::NATIVE_ESCROW_CAPTURE.module,
                native_escrow_capture::enabled,
            ),
        ];
        let catalog = release_catalog().unwrap();
        let base = &catalog.baseline;
        for (module, check) in checks {
            let selected = select(catalog, base, module);
            assert!(!check(base).unwrap());
            assert!(check(&selected).unwrap());
            assert!(!check(base).unwrap());
        }
    }

    #[test]
    fn native_amx_composes_after_other_services_and_kernel_lifecycle_in_either_order() {
        let catalog = release_catalog().unwrap();
        for family in [&catalog.baseline, &catalog.lifecycle] {
            let escrow = select(catalog, family, additions::NATIVE_ESCROW_CAPTURE.module);
            let consent = select(catalog, &escrow, additions::DEFERRED_CONSENT.module);
            for prior in [family, &escrow, &consent] {
                let amx = select(catalog, prior, additions::NATIVE_AMX_CAPTURE.module);
                assert_eq!(catalog.unsupported(&amx), None);
                let lifecycle_after = select(catalog, &amx, additions::RUNTIME_LIFECYCLE.module);
                let lifecycle = select(catalog, prior, additions::RUNTIME_LIFECYCLE.module);
                let amx_after = select(catalog, &lifecycle, additions::NATIVE_AMX_CAPTURE.module);
                assert_eq!(lifecycle_after, amx_after);
            }
        }
    }

    #[test]
    fn native_amx_preserves_other_services_in_either_order() {
        let catalog = release_catalog().unwrap();
        let amx = additions::NATIVE_AMX_CAPTURE.module;
        let family = select(
            catalog,
            &catalog.baseline,
            additions::RUNTIME_LIFECYCLE.module,
        );
        let captured = select(catalog, &family, amx);
        for module in [
            additions::DEFERRED_CONSENT.module,
            additions::NATIVE_ESCROW_CAPTURE.module,
            additions::RESTRICTED_DATASPACE_READ.module,
            additions::NATIVE_GAME_CAPTURE.module,
            additions::CONTRACT_LIFECYCLE.module,
            additions::RUNTIME_RETIREMENT.module,
            additions::IVM_C10.module,
            additions::PARLIAMENT_ANONYMOUS.module,
            additions::CHILD_ADMIN.module,
        ] {
            let other = select(catalog, &family, module);
            let after = select(catalog, &other, amx);
            assert_eq!(catalog.unsupported(&after), None, "{module}");
            assert_eq!(after, select(catalog, &captured, module), "{module}");
        }
    }

    #[test]
    fn child_amx_and_restricted_reads_preserve_both_permission_owners() {
        let catalog = release_catalog().unwrap();
        let (child, _) = catalog.child_foundation().unwrap();
        let amx = additions::NATIVE_AMX_CAPTURE.module;
        let reads = additions::RESTRICTED_DATASPACE_READ.module;
        let read_first = select(catalog, &select(catalog, &child, reads), amx);
        let amx_first = select(catalog, &select(catalog, &child, amx), reads);
        assert_eq!(catalog.unsupported(&read_first), None);
        assert_eq!(read_first, amx_first);
    }

    #[test]
    fn native_amx_consent_and_escrow_converge_in_every_order() {
        let catalog = release_catalog().unwrap();
        let amx = additions::NATIVE_AMX_CAPTURE.module;
        let consent = additions::DEFERRED_CONSENT.module;
        let escrow = additions::NATIVE_ESCROW_CAPTURE.module;
        let activate = |modules: [&str; 3]| {
            modules
                .into_iter()
                .fold(catalog.baseline.clone(), |before, module| {
                    select(catalog, &before, module)
                })
        };
        let expected = activate([consent, escrow, amx]);
        for order in [
            [escrow, consent, amx],
            [consent, amx, escrow],
            [escrow, amx, consent],
            [amx, consent, escrow],
            [amx, escrow, consent],
        ] {
            assert_eq!(activate(order), expected, "{order:?}");
        }
    }
}
