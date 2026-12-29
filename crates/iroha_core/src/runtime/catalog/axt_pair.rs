//! Independently governed ABI V1 host for paired AXT redemption on keyed roots.

use super::*;
use crate::{runtime::AXT_PAIR_MODULE, smartcontracts::ivm::profile::ResolvedIvmProfile};

pub(super) fn profile() -> ResolvedIvmProfile {
    ResolvedIvmProfile::of_id(ivm::IvmProfileId::C10_AXT_PAIR)
}

impl ReleaseCatalog {
    /// Publish only the new host. No existing host, service or genesis recipe changes.
    pub(super) fn compile_axt_pair_profile(&mut self) -> Result<(), CatalogError> {
        let pair = profile();
        let descriptor = DefinitionDescriptorV1::HostProfile(HostProfileDescriptorV1 {
            abi_version: 1,
            abi_hash: pair.abi(),
            metering: pair.metering_id(),
        });
        if !ivm::IvmProfileId::IMPLEMENTED.contains(&pair.id())
            || pair.definition_id() == DefinitionId([0; 32])
            || pair.definition_id() != descriptor.id()?
            || self.definitions.values().any(|definition| {
                matches!(definition, DefinitionDescriptorV1::HostProfile(host)
                    if host.abi_hash == pair.abi() || host.metering == pair.metering_id())
            })
        {
            return Err(CatalogError::UnresolvedSchema(
                "paired AXT host ABI and metering",
            ));
        }
        self.publish(descriptor)?;
        Ok(())
    }

    pub(super) fn draft_axt_pair_profile(
        &self,
        current: &RootSelectionV1,
        published: &impl DefinitionLookup,
        network: NetworkId,
        effective_height: u64,
        qualification: [u8; 32],
    ) -> Result<ChangeSetV1, CatalogError> {
        let fail = |reason: &str| CatalogError::Addition {
            module: AXT_PAIR_MODULE.into(),
            reason: reason.into(),
        };
        // Receipt selection checks both the immutable service closure and keyed State.
        if !self.axt_source_receipts_enabled(current)? {
            return Err(fail(
                "activate keyed AXT source receipts before the paired spend host",
            ));
        }
        let id = profile().definition_id();
        if current.active.binary_search(&id).is_ok() {
            return Err(fail("paired AXT host already active"));
        }
        let descriptor = self
            .definitions
            .get(&id)
            .ok_or_else(|| fail("missing paired AXT host"))?;
        let publish = if published.definition(&id).is_none() {
            vec![descriptor.clone()]
        } else {
            Vec::new()
        };
        let mut successor = current.clone();
        successor.active.push(id);
        successor.active.sort_unstable();
        let change = ChangeSetV1 {
            network,
            root: RootScopeV1::Universal,
            predecessor: current.id()?,
            successor: successor.id()?,
            effective_height,
            publish,
            transitions: vec![SelectionTransitionV1::Activate(id)],
            qualification,
        };
        change
            .apply(current, published)
            .map_err(|error| fail(&error.to_string()))?;
        Ok(change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        runtime::{self, attestation, change_set::PublishedDefinitions},
        smartcontracts::ivm::{host_profile, profile as resolver},
        state::{World, WorldReadOnly as _},
    };
    use iroha_data_model::runtime::axt_source_receipts;

    #[test]
    fn axt_pair_requires_governed_receipts_and_its_own_active_profile() {
        let catalog = release_catalog().unwrap();
        let pair = profile();
        let id = pair.definition_id();
        let network = NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
            iroha_crypto::Hash::prehashed([9; 32]),
        ));
        let mut world = World::new();
        let draft = |world: &World| {
            runtime::draft_addition(&world.view(), network, AXT_PAIR_MODULE, 50, [0x75; 32])
        };
        assert!(
            runtime::draftable_modules()
                .unwrap()
                .contains(&AXT_PAIR_MODULE)
        );
        assert!(attestation::release_host_profiles(catalog).contains(&id));
        assert!(draft(&world).is_err());
        runtime::keyed_state::install_for_test(&mut world);
        assert!(draft(&world).is_err());

        let mut block = world.block();
        // A hand-built successor that selects only this descriptor must not
        // receive support or let a warm artifact execute without its service.
        block
            .runtime_definitions
            .insert(id, catalog.definitions[&id].clone());
        let initial = block.runtime_selection().clone();
        let selection = block.runtime_selection.get_mut();
        selection.active.push(id);
        selection.active.sort_unstable();
        assert_eq!(catalog.unsupported(block.runtime_selection()), Some(id));
        assert!(resolver::resolve_abi_hash(&block, &pair.abi()).is_none());
        assert!(host_profile::ensure_at_height(&block, pair.id(), 1).is_err());
        drop(block);

        let mut block = world.block();
        assert_eq!(block.runtime_selection(), &initial);
        let receipts =
            runtime::draft_addition(&block, network, axt_source_receipts::MODULE, 20, [0x74; 32])
                .unwrap();
        let next = receipts
            .apply(&initial, &PublishedDefinitions(block.runtime_definitions()))
            .unwrap();
        for (key, definition) in next.published {
            block.runtime_definitions.insert(key, definition);
        }
        *block.runtime_selection.get_mut() = next.selection;
        block.commit();
        let change = draft(&world).unwrap();
        assert_eq!(change.root, RootScopeV1::Universal);
        assert_eq!(change.transitions, [SelectionTransitionV1::Activate(id)]);
        assert_eq!(change.publish, [catalog.definitions[&id].clone()]);
        let mut block = world.block();
        assert!(!attestation::committed_host_profiles(&block).contains(&id));
        assert!(host_profile::ensure_at_height(&block, pair.id(), 49).is_err());
        // Publication alone leaves the profile dormant. If the definition
        // already exists, the same selection needs only the activation.
        let published = catalog
            .activation(
                AXT_PAIR_MODULE,
                block.runtime_selection(),
                &catalog.definitions,
                network,
                50,
                [0x75; 32],
            )
            .unwrap();
        assert!(published.publish.is_empty());
        assert_eq!(published.successor, change.successor);
        let next = change
            .apply(
                block.runtime_selection(),
                &PublishedDefinitions(block.runtime_definitions()),
            )
            .unwrap();
        for (key, definition) in next.published {
            block.runtime_definitions.insert(key, definition);
        }
        *block.runtime_selection.get_mut() = next.selection;
        assert_eq!(catalog.unsupported(block.runtime_selection()), None);
        assert_eq!(resolver::resolve_abi_hash(&block, &pair.abi()), Some(pair));
        assert!(attestation::committed_host_profiles(&block).contains(&id));
        assert!(host_profile::ensure_at_height(&block, pair.id(), 50).is_ok());
        block.runtime_selection.get_mut().restrictions = vec![RestrictionEntryV1 {
            definition: id,
            restriction: iroha_data_model::runtime::definition::RestrictionV1::AdmissionClosed(60),
        }];
        assert!(host_profile::ensure_at_height(&block, pair.id(), 59).is_ok());
        assert!(host_profile::ensure_at_height(&block, pair.id(), 60).is_err());
        assert!(host_profile::ensure_at_height(&block, ivm::IvmProfileId::C10_ABI_V1, 60).is_ok());
        block.commit();
        assert!(draft(&world).is_err());
    }
}
