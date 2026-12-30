//! Prevent captured predecessor execution from writing shared SoraFS state after cutover.

use mv::storage::StorageReadOnly as _;

use super::{ADDITION, RootSelectionV1};
use crate::{runtime::change_set::PublishedDefinitions, state::WorldReadOnly};

/// The kernel's normal closure check deliberately permits retained implementations.
/// These particular writers share accounting and settlement state with the successor.
/// Check the same terminal, nested and implicit default bindings used at execution.
pub(super) fn ensure_drained(
    world: &impl WorldReadOnly,
    next: &RootSelectionV1,
    now_ms: u64,
) -> Result<(), String> {
    let published = PublishedDefinitions(world.runtime_definitions());
    for (_, record) in world.runtime_obligations().iter() {
        if !record.is_live(now_ms) {
            continue;
        }
        for &wire in ADDITION.rebinds {
            let index = next
                .bindings
                .binary_search_by(|binding| binding.wire_id.as_str().cmp(wire))
                .map_err(|_| format!("missing SoraFS successor binding for {wire}"))?;
            let successor = &next.bindings[index];
            if record
                .capture
                .implementation_for(wire, &successor.interface, &published)
                .is_some_and(|owner| owner != successor.implementation)
            {
                return Err(format!(
                    "SoraFS activation requires a live registered obligation retaining {wire} to drain"
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use iroha_data_model::{
        isi::{ExecuteTrigger, InstructionBox, sorafs::ExpireReplicationOrder},
        runtime::{
            lifecycle::ObligationKindV1,
            obligation::{CompletionCaptureV1, ObligationId, ObligationRecordV1, terminal_effects},
        },
        sorafs::pin_registry::ReplicationOrderId,
    };
    use iroha_test_samples::ALICE_ID;

    use super::*;
    use crate::{
        runtime::{activate_additions_for_testing, catalog::additions::RUNTIME_LIFECYCLE},
        state::World,
    };

    #[test]
    fn only_live_conflicting_captures_block_activation_including_nested_dispatch() {
        let world = World::default();
        activate_additions_for_testing(&world, RUNTIME_LIFECYCLE.module).unwrap();
        let successor = World::default();
        activate_additions_for_testing(&successor, RUNTIME_LIFECYCLE.module).unwrap();
        activate_additions_for_testing(&successor, ADDITION.module).unwrap();
        let next = successor.runtime_selection.view();
        let mut block = world.block();
        let current = block.runtime_selection.get().clone();
        let id = ObligationId::derive(&ALICE_ID).unwrap();
        for effect in [
            InstructionBox::from(ExpireReplicationOrder::new(
                ReplicationOrderId::new([9; 32]),
                10,
            )),
            ExecuteTrigger::new("captured_work".parse().unwrap()).into(),
        ] {
            let (effects, wires) = terminal_effects(&[effect]).unwrap();
            let capture = CompletionCaptureV1::capture(
                &current,
                &PublishedDefinitions(&block.runtime_definitions),
                &wires,
                1,
            )
            .unwrap();
            let mut record = ObligationRecordV1 {
                owner: ALICE_ID.clone(),
                contract: None,
                kind: ObligationKindV1::Escrow,
                created_at: 1,
                expires_ms: 1_000,
                capture,
                terminal_effects: effects,
            };
            block.runtime_obligations.insert(id, record.clone());
            ensure_drained(&block, &current, 999).expect("unchanged binding is safe");
            assert!(
                super::super::check_transition(&block, &current, next.get(), 999)
                    .unwrap_err()
                    .contains("live registered obligation")
            );
            super::super::check_transition(&block, &current, next.get(), 1_000)
                .expect("expired capture");
            record.terminal_effects[0].performed = true;
            block.runtime_obligations.insert(id, record);
            super::super::check_transition(&block, &current, next.get(), 999)
                .expect("completed capture");
        }
    }
}
