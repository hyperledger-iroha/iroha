//! The separately governed public-lane signature check and its certified anchor write.
use super::*;
use iroha_data_model::isi::mldsa87_transaction_key::SetMlDsa87TransactionKeyV1;

pub(super) const MODULE: &str = "iroha.sumeragi.public_lane.mldsa87.v1";
const CONTRACT: &[u8] = b"iroha:sumeragi:public-lane:mldsa87:v1:certified-global-poststate:unique-native-de-witness:network-height-signing-definition:external-intrinsic-only:ordered-merge-enrollment\0";

fn failure(reason: impl Into<String>) -> CatalogError {
    CatalogError::Addition {
        module: MODULE.into(),
        reason: reason.into(),
    }
}

impl ReleaseCatalog {
    /// Publish the anchor hook independently of enrollment activation. Its identity commits the
    /// exact selected service, immutable signing implementation and enrollment interface.
    pub(super) fn compile_public_lane_signing(&mut self) -> Result<(), CatalogError> {
        let mut hooks = Vec::with_capacity(self.mldsa87_compositions.len());
        for composition in self.mldsa87_compositions.values() {
            let addition = &composition.addition;
            let signing = addition.implementation;
            let Some(DefinitionDescriptorV1::Implementation(native)) =
                self.definitions.get(&signing)
            else {
                return Err(failure("missing transaction signing implementation"));
            };
            let interface = *addition
                .interfaces
                .get(SetMlDsa87TransactionKeyV1::WIRE_ID)
                .ok_or_else(|| failure("missing transaction signing interface"))?;
            let hook = ImplementationDescriptorV1 {
                entrypoint: EntrypointV1::Hook(MODULE.into()),
                code: ImplementationCodeV1::Native {
                    module: MODULE.into(),
                    reference_closure: iroha_crypto::Hash::new_from_chunks(&[CONTRACT, &signing.0])
                        .into(),
                },
                reads: vec![self.world_storage["world.runtime_selection"]],
                writes: vec![],
                scans: vec![],
                events: vec![],
                permissions: vec![],
                parameters: vec![],
                invokes: vec![interface],
                host_profile: None,
                services_profile: native.services_profile,
                limits: native.limits,
            };
            hooks.push((signing, DefinitionDescriptorV1::Implementation(hook)));
        }
        for (signing, hook) in hooks {
            let hook = self.publish(hook)?;
            self.public_lane_signing_hooks.insert(signing, hook);
        }
        Ok(())
    }

    pub(crate) fn public_lane_signing_hook(&self, signing: DefinitionId) -> Option<DefinitionId> {
        self.public_lane_signing_hooks.get(&signing).copied()
    }

    /// A known lane hook is usable only on the universal root and with its exact signing binding.
    pub(in crate::runtime) fn validate_public_lane_signing_selection(
        &self,
        selection: &RootSelectionV1,
        root: &RootScopeV1,
    ) -> Result<(), CatalogError> {
        for (signing, hook) in &self.public_lane_signing_hooks {
            if selection.active.binary_search(hook).is_ok()
                && (*root != RootScopeV1::Universal
                    || self
                        .mldsa87_enrollment_binding(selection)?
                        .is_none_or(|binding| binding.implementation != *signing))
            {
                return Err(failure(
                    "public-lane signing requires its original binding on the universal root",
                ));
            }
        }
        Ok(())
    }

    /// Open the existing signing definition to public-lane certification with a single activation.
    pub(super) fn draft_public_lane_signing(
        &self,
        current: &RootSelectionV1,
        published: &impl DefinitionLookup,
        network: NetworkId,
        effective_height: u64,
        qualification: [u8; 32],
    ) -> Result<ChangeSetV1, CatalogError> {
        let binding = self.mldsa87_enrollment_binding(current)?.ok_or_else(|| {
            failure("public lanes require the selected root transaction signing service")
        })?;
        if [binding.interface, binding.implementation]
            .iter()
            .any(|id| crate::runtime::blocking_restriction(current, id, effective_height).is_some())
        {
            return Err(failure(
                "transaction signing is restricted at the public lane activation height",
            ));
        }
        let hook = self
            .public_lane_signing_hook(binding.implementation)
            .ok_or_else(|| {
                failure("no compiled public-lane hook for the selected signing definition")
            })?;
        let mut successor = current.clone();
        let Err(at) = successor.active.binary_search(&hook) else {
            return Err(failure("the public-lane signing hook is already selected"));
        };
        successor.active.insert(at, hook);
        let change = ChangeSetV1 {
            network,
            root: RootScopeV1::Universal,
            predecessor: current.id()?,
            successor: successor.id()?,
            effective_height,
            qualification,
            publish: published
                .definition(&hook)
                .is_none()
                .then(|| self.definitions[&hook].clone())
                .into_iter()
                .collect(),
            transitions: vec![SelectionTransitionV1::Activate(hook)],
        };
        change
            .apply(current, published)
            .map_err(|e| failure(e.to_string()))?;
        Ok(change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::mldsa87_transaction::{public_lane_definition, selected_definition};
    use iroha_data_model::runtime::definition::{RestrictionEntryV1, RestrictionV1};

    #[test]
    fn lane_hook_activation_preserves_the_signing_binding_and_honors_restrictions_at_the_anchor() {
        let catalog = release_catalog().unwrap();
        let initial = &catalog.baseline;
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::new(b"lane-hook"),
        ));
        let activate = |module: &str, selection: &RootSelectionV1| {
            catalog.activation(module, selection, &catalog.definitions, network, 5, [7; 32])
        };
        assert!(activate(MODULE, initial).is_err());
        assert_eq!(public_lane_definition(initial, 5).unwrap(), None);
        let root = activate(additions::MLDSA87_TRANSACTION_KEYS.module, initial)
            .unwrap()
            .apply(initial, &catalog.definitions)
            .unwrap()
            .selection;
        let signature = selected_definition(&root, 5).unwrap().unwrap();
        assert_eq!(public_lane_definition(&root, 5).unwrap(), None);
        let hook = catalog.public_lane_signing_hook(signature).unwrap();
        let change = activate(MODULE, &root).unwrap();
        assert_eq!(change.transitions, [SelectionTransitionV1::Activate(hook)]);
        let enabled = change.apply(&root, &catalog.definitions).unwrap().selection;
        assert_eq!(enabled.bindings, root.bindings);
        assert_eq!(enabled.services_profile, root.services_profile);
        assert!(activate(MODULE, &enabled).is_err());
        assert!(
            catalog
                .validate_public_lane_signing_selection(&enabled, &RootScopeV1::Universal)
                .is_ok()
        );
        assert!(
            catalog
                .validate_public_lane_signing_selection(
                    &enabled,
                    &RootScopeV1::DataSpace(iroha_model_base::topology::DataSpaceId::new(9))
                )
                .is_err()
        );
        assert_eq!(
            public_lane_definition(&enabled, 5).unwrap(),
            Some(signature)
        );
        let binding = catalog
            .mldsa87_enrollment_binding(&enabled)
            .unwrap()
            .unwrap();
        for id in [hook, signature, binding.interface] {
            let mut restricted = enabled.clone();
            restricted.restrictions.push(RestrictionEntryV1 {
                definition: id,
                restriction: RestrictionV1::AdmissionClosed(8),
            });
            restricted.restrictions.sort_by_key(|r| r.definition);
            assert_eq!(
                public_lane_definition(&restricted, 7).unwrap(),
                Some(signature)
            );
            assert_eq!(public_lane_definition(&restricted, 8).unwrap(), None);
            if id == hook {
                assert_eq!(
                    selected_definition(&restricted, 8).unwrap(),
                    Some(signature)
                );
            }
        }
        let mut partial = enabled;
        partial
            .bindings
            .retain(|b| b.wire_id != SetMlDsa87TransactionKeyV1::WIRE_ID);
        assert!(
            catalog
                .validate_public_lane_signing_selection(&partial, &RootScopeV1::Universal)
                .is_err()
        );
    }
}
