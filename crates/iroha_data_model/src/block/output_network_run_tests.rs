//! A checked run and individual reservations must agree on every counter and bound.

use super::*;
use crate::{
    account::AccountId,
    block::{
        consensus::{NexusFeeReceipt, NexusFeeScheduleInputs, NexusFeeSettlementV1},
        execution_output::NetworkExecutionOutputV1,
        output_budget::{ExecutionOutputLimits, ReservedExecutionOutput},
    },
    nexus::FeeDebitSource,
    transaction::{
        error::{TransactionLimitError, TransactionRejectionReason},
        signed::TransactionResult,
    },
};
use iroha_crypto::{Algorithm, KeyPair};
use iroha_model_base::topology::{DataSpaceId, LaneId};
use iroha_primitives::numeric::Quantity;

fn success(index: u32, lifecycle: bool) -> ExecutionOutputV1 {
    let execution = NetworkExecutionOutputV1 {
        input_index: index,
        result: TransactionResult::new(Ok(Vec::new())),
        completions: Vec::new(),
    };
    if lifecycle {
        ExecutionOutputV1::NetworkWithLifecycle(NetworkExecutionOutputV2 {
            execution,
            trigger_lifecycle: TriggerLifecycleEffectsV1::Complete {
                effects: Vec::new(),
            },
        })
    } else {
        ExecutionOutputV1::Network(execution)
    }
}

/// A successful row with the receipt of its fee, longer than its terminal.
fn paid(index: u32, lifecycle: bool) -> ExecutionOutputV1 {
    let key = KeyPair::from_seed(vec![0x67; 32], Algorithm::Ed25519);
    let receipt = NexusFeeReceipt {
        version: NexusFeeReceipt::VERSION,
        source_id: [7; 32],
        dataspace_id: DataSpaceId::UNIVERSAL,
        lane_id: LaneId::new(1),
        block_height: 8,
        debit_source: FeeDebitSource::Account(AccountId::new(key.public_key().clone())),
        fee_asset_id: "66owaQmAQMuHxPzxUN3bqZ6FJfDa".parse().unwrap(),
        program_revision: None,
        lease_id: None,
        fee_amount: Quantity::from(2_u32),
        settlement: NexusFeeSettlementV1::Burn,
        schedule: NexusFeeScheduleInputs {
            tx_bytes_len: 512,
            instruction_count: 1,
            gas_used: 0,
            base_fee: Quantity::from(2_u32),
            per_byte_fee: Quantity::zero(),
            per_instruction_fee: Quantity::zero(),
            per_gas_unit_fee: Quantity::zero(),
        },
    };
    let mut row = success(index, lifecycle);
    let execution = match &mut row {
        ExecutionOutputV1::Network(execution) => execution,
        ExecutionOutputV1::NetworkWithLifecycle(row) => &mut row.execution,
        _ => unreachable!("Network row"),
    };
    execution.result.set_nexus_fee_receipt(Some(receipt));
    row
}

fn terminal(index: u32, lifecycle: bool) -> ExecutionOutputV1 {
    let mut row = success(index, lifecycle);
    let ExecutionOutputV1::Network(limit) =
        ExecutionOutputV1::network_output_limit_rejection(index)
    else {
        unreachable!("Network terminal")
    };
    match &mut row {
        ExecutionOutputV1::Network(execution) => *execution = limit,
        ExecutionOutputV1::NetworkWithLifecycle(row) => row.execution = limit,
        _ => unreachable!("Network row"),
    }
    row
}

fn budget(count: u32, slot: u64, row: u64, total: u64) -> ExecutionOutputBudget {
    let empty = ExecutionOutputPhaseReservation {
        count: 0,
        terminal_bytes_per_output: 0,
    };
    ExecutionOutputBudget::new(
        ExecutionOutputLimits {
            max_outputs: count,
            max_output_bytes: row,
            max_total_output_bytes: total,
            max_executed_wire_bytes: total + 4096,
        },
        [
            ExecutionOutputPhaseReservation {
                count,
                terminal_bytes_per_output: slot,
            },
            empty,
            empty,
        ],
    )
    .expect("feasible terminal plan")
}

fn measured(indices: core::ops::Range<u32>, lifecycle: bool) -> Vec<MeasuredNetworkRow> {
    indices
        .map(|index| MeasuredNetworkRow::measure(success(index, lifecycle)).expect("measured row"))
        .collect()
}

#[test]
fn checked_run_leaves_the_same_owner_as_successive_reservations() {
    for lifecycle in [false, true] {
        let slot = output_bytes(&terminal(0, lifecycle)).unwrap();
        let mut one = budget(5, slot, slot * 2, slot * 10);
        let mut run = budget(5, slot, slot * 2, slot * 10);
        for index in 0..4 {
            let reservation = one.begin(terminal(index, lifecycle)).unwrap();
            assert!(matches!(
                reservation.finish(success(index, lifecycle)).unwrap(),
                ReservedExecutionOutput::Accepted(_)
            ));
        }
        for part in [0..1, 1..4] {
            let rows = measured(part, lifecycle);
            let admission = run.check_network_run(&rows).unwrap().expect("fitting run");
            run.commit_network_run(admission).unwrap();
        }
        assert_eq!(run.run_counters(0), one.run_counters(0));
        // The last input remains owed by both owners.
        assert!(run.finish().is_err());
    }
}

/// Compare every aggregate bound that covers the terminals, and both sides of
/// the individual bound, for rows shorter and longer than their terminal.
#[test]
fn run_is_refused_exactly_where_an_individual_row_would_exceed_a_bound() {
    let count = 3_u32;
    let builds: [(bool, fn(u32, bool) -> ExecutionOutputV1); 3] =
        [(false, success), (false, paid), (true, paid)];
    for (lifecycle, build) in builds {
        let slot = output_bytes(&terminal(0, lifecycle)).unwrap();
        let row = output_bytes(&build(0, lifecycle)).unwrap();
        let rows: Vec<_> = (0..count)
            .map(|index| MeasuredNetworkRow::measure(build(index, lifecycle)).unwrap())
            .collect();
        let floor = slot * u64::from(count);
        let mut accepted = Vec::new();
        for bound in [row - 1, row.max(slot)] {
            // An owner must always be able to retain its terminal.
            if bound < slot {
                continue;
            }
            for total in floor.max(bound)..=floor.max(row * u64::from(count)) {
                let mut one = budget(count, slot, bound, total);
                let fits = (0..count).all(|index| {
                    matches!(
                        one.begin(terminal(index, lifecycle))
                            .unwrap()
                            .finish(build(index, lifecycle))
                            .unwrap(),
                        ReservedExecutionOutput::Accepted(_)
                    )
                });
                let run = budget(count, slot, bound, total);
                let before = run.run_counters(0);
                let checked = run.check_network_run(&rows).unwrap();
                assert_eq!(checked.is_some(), fits, "total={total} bound={bound}");
                assert_eq!(run.run_counters(0), before);
                if fits {
                    accepted.push((bound, total));
                }
            }
        }
        if row > slot {
            // Only the exact total of all rows fits, and one byte less does not.
            assert_eq!(accepted, [(row, row * u64::from(count))]);
        }
    }
    let (row, slot) = (paid(0, false), terminal(0, false));
    assert!(output_bytes(&row).unwrap() > output_bytes(&slot).unwrap());
}

/// Equal counters do not make a check transferable to an owner whose own
/// limits would refuse the same row.
#[test]
fn a_checked_run_belongs_to_the_limits_it_was_checked_against() {
    let slot = output_bytes(&terminal(0, false)).unwrap();
    let row = output_bytes(&paid(0, false)).unwrap();
    let rows = [MeasuredNetworkRow::measure(paid(0, false)).unwrap()];
    let mut wide = budget(1, slot, row, row * 4);
    let mut narrow = budget(1, slot, row - 1, row * 4);
    assert!(narrow.check_network_run(&rows).unwrap().is_none());
    let foreign = wide.check_network_run(&rows).unwrap().unwrap();
    assert!(narrow.commit_network_run(foreign).is_err());
    let own = wide.check_network_run(&rows).unwrap().unwrap();
    wide.commit_network_run(own).unwrap();
    assert_eq!(wide.finish().unwrap(), (1, row));
}

#[test]
fn stale_foreign_and_unmeasurable_runs_are_refused() {
    let slot = output_bytes(&terminal(0, false)).unwrap();
    let mut owner = budget(2, slot, slot * 2, slot * 8);
    let rows = measured(0..1, false);
    let first = owner.check_network_run(&rows).unwrap().unwrap();
    let second = owner.check_network_run(&rows).unwrap().unwrap();
    owner.commit_network_run(first).unwrap();
    assert!(owner.commit_network_run(second).is_err());
    assert!(owner.check_network_run(measured(1..4, false)).is_err());

    let failed = ExecutionOutputV1::Network(NetworkExecutionOutputV1 {
        input_index: 0,
        result: TransactionResult::new(Err(TransactionRejectionReason::LimitCheck(
            TransactionLimitError {
                reason: "limit".into(),
            },
        ))),
        completions: Vec::new(),
    });
    assert!(MeasuredNetworkRow::measure(failed).is_err());
    let kept = MeasuredNetworkRow::measure(success(7, false)).unwrap();
    assert_eq!(kept.row(), &success(7, false));
    assert_eq!(kept.into_row(), success(7, false));
}
