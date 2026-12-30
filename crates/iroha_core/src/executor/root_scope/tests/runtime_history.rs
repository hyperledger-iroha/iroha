//! A private root owns its startup floor and retirement receipts through its own selection only.

use super::*;
use crate::{
    runtime::{catalog::additions, change_set::PublishedDefinitions},
    state::WorldReadOnly as _,
};
use iroha_data_model::{
    isi::{
        runtime_boundary::RaiseRuntimeStartupFloorV1, runtime_retirement::RetireRuntimeDefinitionV1,
    },
    runtime::{checkpoint::StartupFloorV1, definition::DefinitionId},
};

fn scope(state: &State, ds: DataSpaceId, instruction: &InstructionBox) -> Result<(), String> {
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    bind_scope(&mut tx, ds);
    ensure_instruction_scope(instruction, &ALICE_ID, &mut tx).map_err(|error| error.to_string())
}

fn unowned(result: Result<(), String>) -> bool {
    result.is_err_and(|reason| reason.contains("no reviewed private-root scope owner"))
}

#[test]
fn private_root_owns_its_floor_and_receipts_once_its_selection_installs_their_state() {
    let (state, ds) = private_state();
    let floor: InstructionBox = RaiseRuntimeStartupFloorV1 {
        floor: StartupFloorV1 {
            network: state.network_id,
            height: 1,
            block_hash: [1; 32],
            committed_ms: 1,
        },
        attestations: Vec::new(),
    }
    .into();
    let receipt: InstructionBox = RetireRuntimeDefinitionV1 {
        definition: DefinitionId([7; 32]),
    }
    .into();

    // The baseline selection installs neither State, so a root that has activated nothing
    // refuses both exactly as it did before they had an owner.
    assert!(unowned(scope(&state, ds, &floor)));
    assert!(unowned(scope(&state, ds, &receipt)));

    // The child foundation installs the lifecycle boundaries, not the retirement producer.
    let catalog = crate::runtime::release_catalog().unwrap();
    let (foundation, definitions) = catalog.child_foundation().unwrap();
    assert!(crate::runtime::migration::lifecycle_installed(&foundation));
    assert!(!crate::runtime::retirement::service_enabled(&foundation).unwrap());
    {
        let mut world = state.world.block();
        *world.runtime_selection.get_mut() = foundation;
        for (id, definition) in definitions {
            world.runtime_definitions.insert(id, definition);
        }
        world.commit();
    }
    scope(&state, ds, &floor).unwrap();
    assert!(unowned(scope(&state, ds, &receipt)));

    // The retirement addition's own activation gives the receipt its owner.
    let applied = {
        let world = state.world.view();
        let published = PublishedDefinitions(world.runtime_definitions());
        catalog
            .activation(
                additions::RUNTIME_RETIREMENT.module,
                world.runtime_selection(),
                &published,
                state.network_id,
                3,
                [0x6A; 32],
            )
            .unwrap()
            .apply(world.runtime_selection(), &published)
            .unwrap()
    };
    assert!(crate::runtime::retirement::service_enabled(&applied.selection).unwrap());
    {
        let mut world = state.world.block();
        *world.runtime_selection.get_mut() = applied.selection;
        for (id, definition) in applied.published {
            world.runtime_definitions.insert(id, definition);
        }
        world.commit();
    }
    scope(&state, ds, &floor).unwrap();
    scope(&state, ds, &receipt).unwrap();

    // Ownership is scope only. The floor carries no validator statement and the receipt names
    // no governed exclusion, so their own rules refuse both; neither is local to another
    // data space.
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    bind_scope(&mut tx, ds);
    for instruction in [&floor, &receipt] {
        let refusal = Executor::Initial
            .execute_instruction(&mut tx, &ALICE_ID, instruction)
            .map_err(|error| error.to_string());
        assert!(refusal.is_err() && !unowned(refusal));
    }
    tx.current_dataspace_id = Some(DataSpaceId::new(ds.as_u64() + 1));
    for instruction in [&floor, &receipt] {
        assert!(ensure_instruction_scope(instruction, &ALICE_ID, &mut tx).is_err());
    }
}
