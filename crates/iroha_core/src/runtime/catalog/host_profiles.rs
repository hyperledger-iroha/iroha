//! Immutable host-only additions. Publishing never replaces or activates the baseline.

use super::*;

/// Governed module exposing the independent native execution-header clock.
pub const HEADER_CLOCK_MODULE: &str = "iroha.ivm.execution_header_clock.v1";

/// One immutable host profile available for a governed root selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostProfileAdditionDefinitions {
    /// Release catalog module used to draft its ordinary change set.
    pub module: &'static str,
    /// Exact native semantics, also identified by the admitted artifact ABI hash.
    pub profile: ivm::HostProfileV1,
    /// Content-addressed host definition published and activated by governance.
    pub definition: DefinitionId,
}

impl ReleaseCatalog {
    pub(super) fn publish_host_profile_additions(&mut self) -> Result<(), CatalogError> {
        let profile = ivm::HostProfileV1::ExecutionHeaderClock;
        let definition = self.publish(DefinitionDescriptorV1::HostProfile(
            HostProfileDescriptorV1 {
                abi_version: 1,
                abi_hash: profile.hash(),
                metering: ivm::gas::schedule_hash().into(),
            },
        ))?;
        self.host_profile_definitions.insert(profile, definition);
        self.host_profile_additions
            .push(HostProfileAdditionDefinitions {
                module: HEADER_CLOCK_MODULE,
                profile,
                definition,
            });
        Ok(())
    }

    /// Definition implemented by this release for one exact native host profile.
    #[must_use]
    pub fn host_profile_definition(&self, profile: ivm::HostProfileV1) -> Option<DefinitionId> {
        self.host_profile_definitions
            .get(&profile)
            .copied()
            .filter(|id| self.definitions.contains_key(id))
    }

    /// Draft publication and activation of a host profile, retaining every predecessor
    /// definition, binding, restriction and completion closure unchanged.
    ///
    /// This provides no authority: the existing root governance must authorize and
    /// activate the resulting change set. No old host is retired by this operation.
    /// # Errors
    /// The module is unknown, already active, conflicts with published content, or
    /// the ordinary selection transition is not closed.
    #[allow(clippy::too_many_arguments)]
    pub fn host_profile_activation(
        &self,
        module: &str,
        current: &RootSelectionV1,
        published: &impl DefinitionLookup,
        network: NetworkId,
        root: RootScopeV1,
        effective_height: u64,
        qualification: [u8; 32],
    ) -> Result<ChangeSetV1, CatalogError> {
        let fail = |reason: String| CatalogError::Addition {
            module: module.to_owned(),
            reason,
        };
        let addition = self
            .host_profile_additions
            .iter()
            .find(|entry| entry.module == module)
            .ok_or_else(|| fail("not a host-profile addition of this release".into()))?;
        let id = addition.definition;
        if current.active.binary_search(&id).is_ok() {
            return Err(fail("host profile is already active".into()));
        }
        let descriptor = &self.definitions[&id];
        let publish = match published.definition(&id) {
            Some(existing) if existing != descriptor => {
                return Err(fail("published host identity has different content".into()));
            }
            Some(_) => Vec::new(),
            None => vec![descriptor.clone()],
        };
        let mut successor = current.clone();
        successor.active.push(id);
        successor.active.sort_unstable();
        let change = ChangeSetV1 {
            network,
            root,
            predecessor: current.id()?,
            successor: successor.id()?,
            effective_height,
            publish,
            transitions: vec![SelectionTransitionV1::Activate(id)],
            qualification,
        };
        change
            .apply(current, published)
            .map_err(|error| fail(error.to_string()))?;
        Ok(change)
    }
}
