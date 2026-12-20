//! Per-instruction observations of the current World child's write journals.

use std::collections::{BTreeMap, BTreeSet};

use concread::bptree::{ClonePlanning, Prepaid};
use iroha_model_base::state_path::StatePath;
use mv::storage::AdmittedStoragePolicy;

use crate::state::{
    CellTransaction, LaneConfig, StorageTransaction, TriggerSetTransaction, World,
    WorldTransaction,
    authority_registry::{WORLD_FIELDS, inventory_test_support::world_overlay_names},
};

trait ChildWrites {
    fn touched_rows(&self) -> usize;
}

impl<K: mv::Key, V: mv::Value> ChildWrites for StorageTransaction<'_, K, V> {
    fn touched_rows(&self) -> usize {
        self.touched_entries().len()
    }
}

impl<K: mv::Key, V: mv::Value> ChildWrites for mv::storage::DeferredTransaction<'_, '_, K, V> {
    fn touched_rows(&self) -> usize {
        self.touched_entries().len()
    }
}

// Quantity families wrap a value journal; its private rows and checkpoint touches are disjoint.
impl<K: mv::Key, V: mv::Value> ChildWrites for mv::storage::ValueTransaction<'_, '_, K, V> {
    fn touched_rows(&self) -> usize {
        self.touched_entries().count()
    }
}

impl<K, V, P> ChildWrites for StorageTransaction<'_, K, V, Prepaid<P>>
where
    K: mv::Key,
    V: mv::Value,
    P: AdmittedStoragePolicy + ClonePlanning<K, V> + ClonePlanning<K, Option<V>>,
{
    fn touched_rows(&self) -> usize {
        self.touched_entries().len()
    }
}

impl<V: mv::CellValue, C: Send + Sync + 'static> ChildWrites for CellTransaction<'_, '_, V, C> {
    fn touched_rows(&self) -> usize {
        usize::from(self.touched_value().is_some())
    }
}

impl ChildWrites for TriggerSetTransaction<'_, '_> {
    fn touched_rows(&self) -> usize {
        self.family_write_touch_count_for_testing()
    }
}

macro_rules! observe_fields {
    ($world:ident, $visit:ident; $([$($field:ident,)*])*) => {
        $($($visit(concat!("world.", stringify!($field)), $world.$field.touched_rows());)*)*
    };
}

fn overlay_ids() -> BTreeSet<&'static str> {
    let mut ids: BTreeSet<_> = WORLD_FIELDS.iter().map(|field| field.id).collect();
    assert_eq!(ids.len(), WORLD_FIELDS.len(), "duplicate World field ID");
    // External delivery events have their own owner outside the World overlay.
    assert!(ids.remove("world.external_event_buf"));
    ids
}

impl WorldTransaction<'_, '_> {
    /// Distinct rows touched per World field by this child, including no-op writes.
    /// Inspect before apply or drop. Prior siblings and untouched fields are excluded.
    pub(crate) fn family_writes_for_testing(&self) -> BTreeMap<&'static str, usize> {
        let mut counts = BTreeMap::new();
        let mut visit = |id: &'static str, count| {
            assert!(counts.insert(id, count).is_none(), "duplicate field {id}");
        };
        with_world_overlay_fields!(observe_fields, self, visit);
        // Check every field before filtering, even for an untouched transaction.
        assert_eq!(
            counts.keys().copied().collect::<BTreeSet<_>>(),
            overlay_ids()
        );
        counts.retain(|_, count| *count != 0);
        counts
    }
}

#[test]
fn runtime_baseline_family_writes_include_private_and_structural_quantity_changes() {
    use crate::state::fastpq_quantity_storage::QuantityStorageTransaction;

    let storage = mv::storage::Storage::<u32, u32>::default();
    let mut block = storage.block();
    let mut setup = QuantityStorageTransaction::new(block.value_transaction());
    setup.insert(1, 7);
    setup.apply();
    {
        let mut child = QuantityStorageTransaction::new(block.value_transaction());
        *child.get_mut(&1).unwrap() = 8;
        assert_eq!(child.touched_rows(), 1);
        child.insert(1, 7);
        child.insert(2, 9);
        assert_eq!(child.touched_rows(), 2);
    }
    let sibling = QuantityStorageTransaction::new(block.value_transaction());
    assert_eq!(sibling.touched_rows(), 0);
}

#[test]
fn runtime_baseline_family_writes_match_independent_inventory() {
    let generated: BTreeSet<_> = world_overlay_names()
        .into_iter()
        .map(|name| format!("world.{name}"))
        .collect();
    assert_eq!(
        overlay_ids()
            .into_iter()
            .map(str::to_owned)
            .collect::<BTreeSet<_>>(),
        generated
    );
    let world = World::default();
    let mut block = world.block();
    let child = block.transaction_without_telemetry(LaneConfig::default(), 0);
    assert!(child.family_writes_for_testing().is_empty());
}

#[test]
fn runtime_baseline_family_writes_isolate_siblings_and_count_equal_writes() {
    let world = World::default();
    let mut block = world.block();
    let key: StatePath = "application/value".parse().unwrap();
    let mut setup = block.transaction_without_telemetry(LaneConfig::default(), 0);
    setup.smart_contract_state.insert(key.clone(), vec![2]);
    *setup.soradns_last_publish_ms.get_mut() = Some(12);
    setup.apply();

    let mut child = block.transaction_without_telemetry(LaneConfig::default(), 0);
    assert!(child.family_writes_for_testing().is_empty());
    child.smart_contract_state.insert(key.clone(), vec![2]);
    child.smart_contract_state.insert(key, vec![2]);
    *child.soradns_last_publish_ms.get_mut() = Some(12);
    assert_eq!(
        child.family_writes_for_testing(),
        BTreeMap::from([
            ("world.smart_contract_state", 1),
            ("world.soradns_last_publish_ms", 1),
        ])
    );
    child
        .smart_contract_state
        .remove("absent/noop".parse().unwrap());
    assert_eq!(
        child.family_writes_for_testing(),
        BTreeMap::from([
            ("world.smart_contract_state", 2),
            ("world.soradns_last_publish_ms", 1),
        ])
    );
    drop(child);
    let sibling = block.transaction_without_telemetry(LaneConfig::default(), 0);
    assert!(sibling.family_writes_for_testing().is_empty());
}

#[test]
fn runtime_baseline_family_writes_aggregate_private_trigger_stores() {
    use crate::smartcontracts::isi::triggers::specialized::{
        SpecializedAction, SpecializedTrigger,
    };
    use iroha_data_model::prelude::{
        Executable, ExecuteTriggerEventFilter, InstructionBox, Repeats, TriggerId,
    };
    use iroha_primitives::const_vec::ConstVec;

    let world = World::default();
    let mut block = world.block();
    let mut child = block.transaction_without_telemetry(LaneConfig::default(), 0);
    let id: TriggerId = "family_writes".parse().unwrap();
    let action = SpecializedAction::new(
        Executable::Instructions(ConstVec::from(Vec::<InstructionBox>::new())),
        Repeats::Exactly(2),
        iroha_test_samples::ALICE_ID.clone(),
        ExecuteTriggerEventFilter::new(),
    )
    .unwrap();
    assert!(
        child
            .triggers
            .add_by_call_trigger(SpecializedTrigger::new(id, action))
            .unwrap()
    );
    // The action, ID index and active ID index each own one row.
    assert_eq!(
        child.family_writes_for_testing(),
        BTreeMap::from([("world.triggers", 3)])
    );
}
