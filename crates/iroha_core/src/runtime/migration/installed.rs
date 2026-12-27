//! Read-only inspection of retained instruction frames and installed storage rows.
//!
//! The installed descriptor identifies a nominal codec. The source projections
//! additionally enforce its frozen recursive shape. This is a preflight over
//! bytes from the same authenticated State, never an instruction resolver,
//! migration stage, proof of row membership or approval to activate a change.

use iroha_data_model::{
    NetworkId,
    isi::{
        installed_sccp::storage::{MigrationError, TABLES},
        layout_successors::LAYOUTS,
    },
    runtime::definition::{
        DefinitionDescriptorV1, DefinitionId, DefinitionLookup, RootSelectionV1,
    },
};

use super::MigrationResult;
use crate::{
    execution_attempt::canonical_decode_attempt_error,
    runtime::{ReleaseCatalog, change_set::PublishedDefinitions, release_catalog},
    state::{StateReadOnly, WorldReadOnly},
};

/// Source codecs bound to one view's installed definitions and genesis domain.
pub struct InstalledSource<'view> {
    catalog: &'static ReleaseCatalog,
    selection: &'view RootSelectionV1,
    network: NetworkId,
}

impl<'view> InstalledSource<'view> {
    /// Check the source once before inspecting a sequence of records in the view.
    ///
    /// # Errors
    /// Refuse a missing, unsupported or inconsistent definition. A descriptor
    /// supplied under a known ID still has to equal the compiled descriptor.
    pub fn bind(state: &'view impl StateReadOnly) -> Result<Self, String> {
        let world = state.world();
        let selection = world.runtime_selection();
        let published = PublishedDefinitions(world.runtime_definitions());
        let catalog = release_catalog().map_err(|error| error.to_string())?;
        selection
            .check_closure(&published)
            .map_err(|error| error.to_string())?;
        if let Some(id) = catalog.unsupported(selection) {
            return Err(format!("unsupported source definition {id}"));
        }
        for id in [
            &selection.kernel,
            &selection.commitment_profile,
            &selection.services_profile,
        ]
        .into_iter()
        .chain(&selection.installed_storage)
        .chain(&selection.active)
        {
            if published.definition(id) != catalog.definitions.get(id) {
                return Err(format!("source descriptor differs from release for {id}"));
            }
        }
        Ok(Self {
            catalog,
            selection,
            network: *state.network_id(),
        })
    }

    // Retained rows must be checked against the same source as their storage ID.
    pub(in crate::runtime) fn network(&self) -> &NetworkId {
        &self.network
    }

    /// Check the exact framed source payload under its original wire and
    /// interface identities. This produces no executable or signature.
    ///
    /// # Errors
    /// Refuse an unselected or replacement interface, an unrelated or new
    /// wire ID, or an invalid payload. Local decoder refusals remain retryable.
    pub fn check_instruction(
        &self,
        interface: DefinitionId,
        wire_id: &str,
        frame: &[u8],
    ) -> MigrationResult<()> {
        let pair = LAYOUTS
            .iter()
            .find(|pair| pair.installed == wire_id)
            .ok_or("wire ID has no installed layout projection")?;
        let binds = |selection: &RootSelectionV1| {
            selection
                .bindings
                .binary_search_by(|binding| binding.wire_id.as_str().cmp(wire_id))
                .is_ok_and(|index| selection.bindings[index].interface == interface)
        };
        // Ironwood replaced event identities and contract statements while
        // retaining the public instruction grammar. Select by exact interface
        // ID before invoking the one installed decoder.
        if !binds(self.selection)
            || !(binds(&self.catalog.baseline)
                || self
                    .catalog
                    .ironwood
                    .as_ref()
                    .is_some_and(|owner| binds(&owner.selection)))
        {
            return Err("source interface identity mismatch".into());
        }
        norito::core::classify_decode_attempt(|| pair.validate(wire_id, frame))
            .map_err(|error| canonical_decode_attempt_error(error, |cause| cause.to_string()))
    }

    /// Check an authenticated bare compact row from the given installed
    /// storage and borrow the two unchanged leaves of its projection.
    ///
    /// # Errors
    /// Refuse an unrelated table, changed identity, or failed projection.
    /// Local decoder refusals remain retryable.
    pub fn sccp_row<'row>(
        &self,
        storage: DefinitionId,
        key: &'row [u8],
        value: &'row [u8],
    ) -> MigrationResult<(&'row [u8], &'row [u8])> {
        let namespace = self.selected_storage(storage)?;
        let table = TABLES
            .iter()
            .find(|table| table.namespace() == namespace)
            .ok_or("no SCCP projection for source table")?;
        table
            .project(&self.network, key, value)
            .map_err(|error| match error {
                MigrationError::Source(cause) | MigrationError::Target(cause) => {
                    canonical_decode_attempt_error(cause, |error| error.to_string())
                }
                other => other.to_string().into(),
            })
    }

    // Both bare leaves and complete frames must first resolve to an installed
    // source owner. Never dispatch by a namespace supplied by the caller.
    pub(in crate::runtime) fn selected_storage(
        &self,
        storage: DefinitionId,
    ) -> Result<&str, &'static str> {
        let Some(DefinitionDescriptorV1::Storage(descriptor)) =
            self.catalog.definitions.get(&storage)
        else {
            return Err("unknown source storage");
        };
        if self
            .selection
            .installed_storage
            .binary_search(&storage)
            .is_err()
            || self
                .catalog
                .baseline
                .installed_storage
                .binary_search(&storage)
                .is_err()
            || self
                .catalog
                .world_storage
                .get(descriptor.namespace.as_str())
                != Some(&storage)
        {
            return Err("source storage is not the installed World definition");
        }
        Ok(&descriptor.namespace)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        execution_attempt::ExecutionAttemptError::{Deferred, Rejected},
        kura::Kura,
        query::store::LiveQueryStore,
        state::{State, World},
    };
    use iroha_data_model::{
        bridge::SccpNetworkV1,
        isi::{installed_sccp, sccp},
    };
    use norito::{codec::encode_bare_with_layout, core::WireLayout};

    fn test_state(world: World) -> State {
        State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        )
    }

    #[test]
    fn preflight_rejects_a_substituted_descriptor_under_its_original_id() {
        let world = World::default();
        let catalog = release_catalog().unwrap();
        let storage = catalog.world_storage["world.sccp_routes"];
        let mut descriptor = catalog.definitions[&storage].clone();
        let DefinitionDescriptorV1::Storage(table) = &mut descriptor else {
            unreachable!()
        };
        table.invariants[0] ^= 1;
        let mut block = world.block();
        block.runtime_definitions.insert(storage, descriptor);
        block.commit();
        let state = test_state(world);
        assert!(InstalledSource::bind(&state.view()).is_err());
    }

    #[test]
    fn preflight_never_relabels_a_replacement_payload_or_crosses_interfaces() {
        let state = test_state(World::default());
        let view = state.view();
        let source = InstalledSource::bind(&view).unwrap();
        let wire = "iroha.instruction.v1::sccp::RecordSccpMessage";
        let id = source
            .selection
            .bindings
            .iter()
            .find(|binding| binding.wire_id == wire)
            .unwrap()
            .interface;
        let frame = norito::encode_canonical(&installed_sccp::RecordSccpMessage {
            network: installed_sccp::SccpNetworkV1::TonTestnet,
            expected_revision: 1,
            amount: 1_u32.into(),
            recipient: vec![7; 32],
        })
        .unwrap();
        source.check_instruction(id, wire, &frame).unwrap();
        let limits = norito::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX);
        assert!(matches!(
            norito::with_decode_limits_scope(limits, || source.check_instruction(id, wire, &frame)),
            Err(Deferred(_))
        ));
        source.check_instruction(id, wire, &frame).unwrap();
        let replacement = norito::encode_canonical(&sccp::RecordSccpMessage {
            network: SccpNetworkV1::TonTestnetKusd,
            expected_revision: 1,
            amount: 1_u32.into(),
            recipient: vec![7; 32],
        })
        .unwrap();
        assert!(matches!(
            source.check_instruction(id, wire, &replacement),
            Err(Rejected(_))
        ));
        assert!(matches!(
            source.check_instruction(source.selection.kernel, wire, &frame),
            Err(Rejected(_))
        ));
        for pair in LAYOUTS {
            assert!(matches!(
                source.check_instruction(id, pair.successor, &frame),
                Err(Rejected(_))
            ));
        }

        let extension = source.catalog.ironwood.as_ref().unwrap();
        let world = World::default();
        let mut block = world.block();
        for &added in &extension.definitions {
            block
                .runtime_definitions
                .insert(added, source.catalog.definitions[&added].clone());
        }
        *block.runtime_selection.get_mut() = extension.selection.clone();
        block.commit();
        let ironwood = test_state(world);
        let ironwood_view = ironwood.view();
        let selected = InstalledSource::bind(&ironwood_view).unwrap();
        let new_id = selected
            .selection
            .bindings
            .iter()
            .find(|binding| binding.wire_id == wire)
            .unwrap()
            .interface;
        assert_ne!(id, new_id);
        selected.check_instruction(new_id, wire, &frame).unwrap();
        assert!(matches!(
            selected.check_instruction(id, wire, &frame),
            Err(Rejected(_))
        ));
        assert!(matches!(
            selected.check_instruction(new_id, wire, &replacement),
            Err(Rejected(_))
        ));
    }

    #[test]
    fn preflight_checks_the_selected_table_and_preserves_enclosing_refusals() {
        let state = test_state(World::default());
        let view = state.view();
        let source = InstalledSource::bind(&view).unwrap();
        let storage = source.catalog.world_storage["world.sccp_pending_counts"];
        let key = encode_bare_with_layout(&(SccpNetworkV1::TonTestnet, 1_u32), WireLayout::Compact)
            .unwrap();
        let value = encode_bare_with_layout(&(2_u64, 3_u64), WireLayout::Compact).unwrap();
        let limits = norito::DecodeLimits::new(usize::MAX, 0, usize::MAX, usize::MAX, usize::MAX);
        assert!(matches!(
            norito::with_decode_limits_scope(limits, || source.sccp_row(storage, &key, &value)),
            Err(Deferred(_))
        ));
        assert_eq!(
            source.sccp_row(storage, &key, &value).unwrap(),
            (key.as_slice(), value.as_slice())
        );
        for other in [
            source.selection.kernel,
            source.catalog.world_storage["world.game_sessions"],
            source.catalog.world_storage["world.replay_game_sessions"],
        ] {
            assert!(matches!(
                source.sccp_row(other, &key, &value),
                Err(Rejected(_))
            ));
        }
        let new =
            encode_bare_with_layout(&(SccpNetworkV1::TonTestnetKusd, 1_u32), WireLayout::Compact)
                .unwrap();
        assert!(matches!(
            source.sccp_row(storage, &new, &value),
            Err(Rejected(_))
        ));
    }
}
