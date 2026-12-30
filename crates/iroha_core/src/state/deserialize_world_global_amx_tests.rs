//! Global AMX snapshot generations must succeed or refuse as a single original-pool operation.

use super::*;
use crate::sumeragi::amx::RetainedGlobalAmx;
use iroha_allocation::AllocationBudget;
use iroha_data_model::{
    sumeragi_amx::{AmxForeignInstanceV1, SumeragiAmxState},
    sumeragi_finality::{
        CertifiedResultScope, authenticated_genesis, test_fixtures::NativeFinalityFixture,
    },
};
use iroha_model_base::topology::DataSpaceId;

fn snapshot(current: &SumeragiAmxState, undo: &SumeragiAmxState) -> String {
    let cell = Cell::new(undo.clone());
    let mut block = cell.block();
    *block.get_mut() = current.clone();
    block.commit();
    json::to_json(&cell).unwrap()
}

fn generations() -> (SumeragiAmxState, SumeragiAmxState) {
    let fixture = NativeFinalityFixture::start("amx-global-snapshot");
    let tracker = AmxForeignInstanceV1::new(
        fixture.verifier().instance().0,
        authenticated_genesis(fixture.genesis())
            .unwrap()
            .into_parts()
            .0,
        CertifiedResultScope::NonGlobal,
    )
    .unwrap();
    let mut previous = SumeragiAmxState::default();
    previous
        .register_dataspace(DataSpaceId::new(4), tracker.clone())
        .unwrap();
    let mut current = previous.clone();
    current
        .register_dataspace(DataSpaceId::new(5), tracker)
        .unwrap();

    (current, previous)
}

/// Restore a real current and undo cell while a certified reader borrows the
/// same original pool. Only the ordinary canonical restoration path may install it.
pub(crate) fn restore_pair(
    pool: &AllocationBudget,
) -> Cell<RetainedGlobalAmx, iroha_allocation::AllocationCharge> {
    let (current, previous) = generations();
    let field = snapshot(&current, &previous);
    let raw = format!("{{\"sumeragi_amx\":{field}}}");
    let mut map = SnapshotJsonMap::parse(&raw, "world").unwrap();
    let restored = take_global_amx(&mut map, pool).unwrap();
    assert!(map.is_empty());
    assert_eq!(&**restored.view().get(), &current);
    assert_eq!(
        restored.predecessor_view().get().as_deref(),
        Some(&previous)
    );
    restored
}

#[test]
fn global_amx_restore_retains_raw_source_until_both_graphs_and_shells_are_funded() {
    let (current, previous) = generations();
    let pool = AllocationBudget::new(2 << 20);
    let graphs = [
        RetainedGlobalAmx::admit(&current, &pool).unwrap(),
        RetainedGlobalAmx::admit(&previous, &pool).unwrap(),
    ];
    let graph_bytes = pool.reserved_bytes();
    drop(graphs);
    assert_eq!(pool.reserved_bytes(), 0);
    let demand = graph_bytes
        + mv::cell::CellInitialization::<RetainedGlobalAmx>::allocation_layouts()
            .into_iter()
            .map(|layout| layout.size())
            .sum::<usize>();
    let field = snapshot(&current, &previous);
    let raw = format!("{{\"sumeragi_amx\":{field}}}");
    let mut map = SnapshotJsonMap::parse(&raw, "world").unwrap();
    let original = match map.get("sumeragi_amx").unwrap() {
        SnapshotJsonField::Borrowed { raw } => raw.as_ptr(),
        SnapshotJsonField::Owned(_) => panic!("expected original raw field"),
    };
    // While flattening the larger current cut both its scratch and final ledgers
    // overlap. The predecessor's scratch has already retired at this point.
    let scratch = current.dataspaces.len()
        * std::mem::size_of::<iroha_allocation::ChargedBuffer<iroha_allocation::AllocationCharge>>(
        )
        + current
            .dataspaces
            .iter()
            .map(|space| {
                let members = space.tracker.current.committee.len();
                (1 + 2 * members) * std::mem::size_of::<iroha_allocation::AllocationCharge>()
            })
            .sum::<usize>();
    let peak = demand + scratch;
    for limit in [graph_bytes - 1, demand - 1, peak - 1] {
        pool.set_limit_bytes(limit);
        assert!(take_global_amx(&mut map, &pool).is_err());
        assert_eq!(pool.reserved_bytes(), 0);
        assert!(
            matches!(map.get("sumeragi_amx"), Some(SnapshotJsonField::Borrowed { raw }) if raw.as_ptr() == original)
        );
    }
    pool.set_limit_bytes(peak);
    let restored = take_global_amx(&mut map, &pool).unwrap();
    assert!(map.is_empty());
    assert_eq!(pool.reserved_bytes(), demand);
    assert_eq!(&**restored.view().get(), &current);
    assert_eq!(
        restored.predecessor_view().get().as_deref(),
        Some(&previous)
    );
    assert_eq!(json::to_json(&restored).unwrap(), field);

    let mut invalid = previous;
    invalid.dataspaces.push(invalid.dataspaces[0].clone());
    let field = snapshot(&current, &invalid);
    let raw = format!("{{\"sumeragi_amx\":{field}}}");
    let mut map = SnapshotJsonMap::parse(&raw, "world").unwrap();
    pool.set_limit_bytes(4 * peak);
    assert!(matches!(
        take_global_amx(&mut map, &pool),
        Err(StateRestoreError::Serialization(_))
    ));
    assert!(map.get("sumeragi_amx").is_some());
    assert_eq!(pool.reserved_bytes(), demand);
}

#[test]
fn global_amx_snapshot_requires_original_canonical_bytes_and_complete_cell_framing() {
    let pool = AllocationBudget::new(1 << 20);
    let plain = Cell::new(SumeragiAmxState::default());
    let field = json::to_json(&plain).unwrap();
    // Duplicate keys are refused when indexing the world, before AMX takes custody.
    let duplicate = field.replacen(
        "\"transactions\":[]",
        "\"transactions\":[],\"transactions\":[]",
        1,
    );
    assert_ne!(duplicate, field);
    let raw = format!("{{\"sumeragi_amx\":{duplicate}}}");
    assert!(matches!(
        SnapshotJsonMap::parse(&raw, "world"),
        Err(json::Error::InvalidField { field, message })
            if field == "world" && message == "JSON error: duplicate field `transactions`"
    ));
    assert_eq!(pool.reserved_bytes(), 0);

    // Use the production lexical index so the typed AMX decoder sees duplicate keys.
    for bad in [
        field.replacen('{', "{ ", 1),
        field.replace("\"revert\":null,", ""),
        duplicate,
    ] {
        assert_ne!(bad, field);
        let raw = format!("{{\"sumeragi_amx\":{bad}}}");
        let mut map = SnapshotJsonMap::parse_world_fixture(&raw).unwrap();
        assert!(matches!(
            take_global_amx(&mut map, &pool),
            Err(StateRestoreError::Serialization(_))
        ));
        assert!(map.get("sumeragi_amx").is_some());
        assert_eq!(pool.reserved_bytes(), 0);
    }

    let raw = format!("{{\"sumeragi_amx\":{field}}}");
    let mut map = SnapshotJsonMap::parse_world_fixture(&raw).unwrap();
    let restored = take_global_amx(&mut map, &pool).unwrap();
    assert_eq!(json::to_json(&restored).unwrap(), field);
    assert!(map.is_empty());
}
