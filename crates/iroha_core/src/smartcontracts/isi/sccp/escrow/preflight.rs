//! Exact original-pool owners for the bounded SCCP release input graph.

use super::*;
use crate::execution_attempt::{ExecutionAttemptError, ExecutionDeferred};
use iroha_allocation::{AllocationRefusal, AllocationReservation, ChargedBufferError};
use iroha_primitives::numeric::{ChargedQuantity, QuantityAccumulator, QuantityBackingError};
use std::alloc::Layout;

fn refuse(message: &'static str) -> Error {
    Error::InvariantViolation(message.into())
}

fn local(tx: &StateTransaction<'_, '_>, error: impl Into<ExecutionDeferred>) -> Error {
    tx.world
        .attempt_error_to_instruction_error(ExecutionAttemptError::Deferred(error.into()))
}

pub(in crate::smartcontracts::isi) fn buffer_error(
    tx: &StateTransaction<'_, '_>,
    error: ChargedBufferError,
) -> Error {
    match error {
        ChargedBufferError::Admission(error) => local(tx, error),
        error @ ChargedBufferError::Allocator { .. } => local(
            tx,
            iroha_allocation::AllocatorRefusal::try_from(error).expect("matched physical refusal"),
        ),
    }
}

fn add_preflight_demand(
    tx: &StateTransaction<'_, '_>,
    demand: &mut usize,
    bytes: usize,
) -> Result<(), Error> {
    *demand = demand
        .checked_add(bytes)
        .ok_or_else(|| local(tx, AllocationRefusal::DemandOverflow))?;
    Ok(())
}

fn reserve_preflight(
    tx: &StateTransaction<'_, '_>,
    bytes: usize,
) -> Result<AllocationReservation, Error> {
    tx.world
        .sccp_committee_generations
        .allocation_budget()
        .try_reserve_bytes(bytes)
        .map_err(|error| local(tx, error))
}

fn quantity_layout(
    tx: &StateTransaction<'_, '_>,
    value: &QuantityAccumulator,
) -> Result<Layout, Error> {
    value
        .admission_layout()
        .map_err(|_| local(tx, AllocationRefusal::DemandOverflow))
}

fn materialize_quantity(
    tx: &StateTransaction<'_, '_>,
    value: QuantityAccumulator,
    reservation: &mut AllocationReservation,
) -> Result<ChargedQuantity, Error> {
    let budget = tx.world.sccp_committee_generations.allocation_budget();
    if !reservation.belongs_to(budget) {
        return Err(local(
            tx,
            ivm::error::ExecutionDeferral::LocalInvariantViolation,
        ));
    }
    let layout = quantity_layout(tx, &value)?;
    let charge = reservation
        .try_split(layout)
        .map_err(|_| local(tx, ivm::error::ExecutionDeferral::LocalInvariantViolation))?;
    // SPEC: §13.4 HC973 moves a real, exact digit allocation to an equal-limit
    // foreign pool. Consume the original slice so the aggregate still closes.
    #[cfg(all(test, sumeragi_core_mutation = "HC973"))]
    let substitute = iroha_allocation::AllocationBudget::new(budget.limit_bytes());
    #[cfg(all(test, sumeragi_core_mutation = "HC973"))]
    let (budget, charge) = {
        drop(charge);
        let mut replacement = substitute
            .try_reserve_layouts([layout])
            .map_err(|error| local(tx, error))?;
        (
            &substitute,
            replacement
                .try_split(layout)
                .expect("exact substituted quantity"),
        )
    };
    ChargedQuantity::try_from_accumulator_charge(value, budget, charge).map_err(
        |(charge, error)| {
            drop(charge);
            match error {
                QuantityBackingError::Allocation(
                    original @ iroha_allocation::ChargedBufferFromChargeError::Allocator { .. },
                ) => local(
                    tx,
                    iroha_allocation::AllocatorRefusal::try_from(original)
                        .expect("matched physical quantity refusal"),
                ),
                _ => local(tx, ivm::error::ExecutionDeferral::LocalInvariantViolation),
            }
        },
    )
}

/// Bounded immutable inputs prepared before recipient registration or pending writes.
/// The definition, 50-byte account commitment and scope are inline. Only the
/// individual and cumulative quantity digits require physical backing.
pub(in crate::smartcontracts::isi::sccp) struct PreparedReleases {
    escrow: AssetId,
    credits: [Option<(AssetId, ChargedQuantity, ChargedQuantity)>; 2],
}

impl PreparedReleases {
    pub(in crate::smartcontracts::isi::sccp) fn new(
        tx: &StateTransaction<'_, '_>,
        network: SccpNetworkV1,
        credits: &[Option<(&AccountId, u128)>; 2],
    ) -> Result<Option<Self>, (usize, Error)> {
        if credits.iter().all(Option::is_none) {
            return Ok(None);
        }
        let route = store::routes::get(&*tx.world, &network)
            .ok_or_else(|| (0, refuse("SCCP route is not registered")))?;
        let definition = route_asset(network).map_err(|error| (0, error))?;
        let mut demand = 0;
        let mut plans = [None, None];
        let mut cumulative = QuantityAccumulator::zero();
        for (index, (to, value)) in credits.iter().flatten().enumerate() {
            let plan = (|| {
                let amount = QuantityAccumulator::from_scaled_u128(*value, SCCP_ASSET_SCALE)
                    .map_err(|_| refuse("SCCP amount is outside the canonical quantity domain"))?;
                cumulative
                    .try_add_accumulator(&amount)
                    .map_err(|_| refuse("SCCP release amount overflow"))?;
                add_preflight_demand(tx, &mut demand, quantity_layout(tx, &amount)?.size())?;
                add_preflight_demand(tx, &mut demand, quantity_layout(tx, &cumulative)?.size())?;
                Ok((*to, amount, cumulative))
            })()
            .map_err(|error| (index, error))?;
            plans[index] = Some(plan);
        }
        // SPEC: §13.4 HC982 allocates the first real amount before full admission.
        #[cfg(all(test, sumeragi_core_mutation = "HC982"))]
        let _premature_amount = (|| {
            let (_, first, _) = plans[0].expect("at least one occupied credit");
            let mut prefix = reserve_preflight(tx, quantity_layout(tx, &first)?.size())?;
            materialize_quantity(tx, first, &mut prefix)
        })()
        .map_err(|error| (0, error))?;
        // Admit all four possible magnitudes at once so no refundable prefix
        // can wake this attempt when the remainder would exceed capacity.
        let mut reservation = reserve_preflight(tx, demand).map_err(|error| (0, error))?;
        let escrow = AssetId::new(definition.clone(), route.escrow.clone());
        let mut prepared = Self {
            escrow,
            credits: [None, None],
        };
        for (index, (account, amount, cumulative)) in plans.into_iter().flatten().enumerate() {
            let result = (|| {
                let destination = AssetId::new(definition.clone(), account.clone());
                let amount = materialize_quantity(tx, amount, &mut reservation)?;
                let cumulative = materialize_quantity(tx, cumulative, &mut reservation)?;
                Ok((destination, amount, cumulative))
            })()
            .map_err(|error| (index, error))?;
            prepared.credits[index] = Some(result);
        }
        if reservation.remaining_bytes() != 0 {
            return Err((
                0,
                refuse("SCCP preflight complete input reservation mismatch"),
            ));
        }
        Ok(Some(prepared))
    }

    pub(in crate::smartcontracts::isi::sccp) fn check(
        &self,
        tx: &StateTransaction<'_, '_>,
    ) -> Result<(), (usize, Error)> {
        let credits = self.credits.each_ref().map(|credit| {
            credit
                .as_ref()
                .map(|(id, amount, cumulative)| (id, amount.get(), cumulative.get()))
        });
        asset_isi::precheck_sccp_escrow_releases(tx, &self.escrow, &credits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smartcontracts::isi::sccp::test_support::{authority, funded_xor_state, header};
    use iroha_allocation::AllocationBudget;
    use iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id;

    fn multisig_holder() -> AccountId {
        use crate::smartcontracts::isi::sccp::test_support::authority_key;
        use iroha_data_model::account::{MultisigMember, MultisigPolicy};

        let members = (1..=3)
            .map(|seed| MultisigMember::new(authority_key(seed), 1).unwrap())
            .collect();
        AccountId::new_multisig(MultisigPolicy::new(2, members).unwrap())
    }

    fn expected_bytes() -> usize {
        [123, 123, u128::MAX - 123, u128::MAX]
            .into_iter()
            .map(|value| {
                QuantityAccumulator::from_scaled_u128(value, SCCP_ASSET_SCALE)
                    .unwrap()
                    .admission_layout()
                    .unwrap()
                    .size()
            })
            .sum()
    }

    #[test]
    fn bounded_inputs_keep_exact_original_charges_until_drop_and_unwind() {
        let _fixture_retirement_pin = crossbeam_epoch::pin();
        let holder = authority(1);
        let state = funded_xor_state(&holder, 10_000_000_000);
        let mut block = state.block(header(1));
        let mut tx = block.transaction();
        create_route_escrows(&mut tx).unwrap();
        let network = SccpNetworkV1::EthereumMainnet;
        let route = store::routes::get(&*tx.world, &network).unwrap();
        let recipient = authority(9);
        let credits = [
            Some((&holder, 123_u128)),
            Some((&recipient, u128::MAX - 123)),
        ];
        let budget = tx
            .world
            .sccp_committee_generations
            .allocation_budget()
            .clone();
        let baseline = budget.reserved_bytes();
        let expected = expected_bytes();
        let foreign = AllocationBudget::new(budget.limit_bytes());
        let prepared = PreparedReleases::new(&tx, network, &credits)
            .unwrap()
            .unwrap();
        assert_eq!(prepared.escrow.account(), &route.escrow);
        for ((id, amount, cumulative), account) in
            prepared.credits.iter().flatten().zip([&holder, &recipient])
        {
            assert_eq!(id.account(), account);
            assert!(
                amount.belongs_to(&budget) && cumulative.belongs_to(&budget),
                "HC973 preflight quantity backing must retain the original allocation pool"
            );
            assert!(!amount.belongs_to(&foreign));
        }
        assert_eq!(budget.reserved_bytes(), baseline + expected);
        assert_eq!(
            prepared.credits[1].as_ref().unwrap().2.get(),
            &unit_quantity(u128::MAX).unwrap()
        );
        drop(prepared);
        assert_eq!(budget.reserved_bytes(), baseline);
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _prepared = PreparedReleases::new(&tx, network, &credits)
                .unwrap()
                .unwrap();
            panic!("controlled release-preflight unwind");
        }));
        assert!(unwound.is_err());
        assert_eq!(budget.reserved_bytes(), baseline);
        assert!(!tx.is_execution_deferred());
    }

    #[test]
    fn physical_quantity_refusals_retire_each_partial_prefix_with_inline_identifiers() {
        let _fixture_retirement_pin = crossbeam_epoch::pin();
        let holder = multisig_holder();
        let recipient = authority(9);
        let definition = sccp_taira_xor_asset_definition_id();
        assert_eq!(
            crate::test_allocations::allocations_during(|| {
                std::hint::black_box(AssetId::new(definition.clone(), holder.clone()));
                std::hint::black_box(AssetId::new(definition.clone(), recipient.clone()));
            }),
            0
        );
        let layout = QuantityAccumulator::from_scaled_u128(123, SCCP_ASSET_SCALE)
            .unwrap()
            .admission_layout()
            .unwrap();
        assert_eq!(
            layout,
            QuantityAccumulator::from_scaled_u128(246, SCCP_ASSET_SCALE)
                .unwrap()
                .admission_layout()
                .unwrap()
        );
        for occurrence in 0..4 {
            let state = funded_xor_state(&holder, 10_000_000_000);
            let mut block = state.block(header(1));
            let mut tx = block.transaction();
            create_route_escrows(&mut tx).unwrap();
            let budget = tx
                .world
                .sccp_committee_generations
                .allocation_budget()
                .clone();
            let baseline = budget.reserved_bytes();
            let (result, refused) = crate::test_allocations::refuse_layout_occurrence_during(
                layout,
                occurrence,
                || {
                    PreparedReleases::new(
                        &tx,
                        SccpNetworkV1::EthereumMainnet,
                        &[Some((&holder, 123)), Some((&recipient, 123))],
                    )
                },
            );
            assert!(
                refused,
                "selected concrete backing must reach the allocator"
            );
            assert!(matches!(result, Err((index, _)) if index == occurrence / 2));
            assert!(tx.is_execution_deferred());
            let reason = tx.borrow_execution_deferral().unwrap();
            assert!(reason.allocator_refusal().is_some());
            assert!(
                reason.allocation_refusal().is_none(),
                "physical failures have no fabricated pool wait"
            );
            assert_eq!(budget.reserved_bytes(), baseline);
        }
    }

    #[test]
    fn exhausted_original_pool_refuses_before_building_any_release_input() {
        let _fixture_retirement_pin = crossbeam_epoch::pin();
        let holder = authority(1);
        let state = funded_xor_state(&holder, 10_000_000_000);
        let mut block = state.block(header(1));
        let mut tx = block.transaction();
        create_route_escrows(&mut tx).unwrap();
        let budget = tx
            .world
            .sccp_committee_generations
            .allocation_budget()
            .clone();
        let baseline = budget.reserved_bytes();
        let held = budget
            .try_reserve_bytes(budget.limit_bytes() - baseline)
            .unwrap();
        assert!(
            PreparedReleases::new(
                &tx,
                SccpNetworkV1::EthereumMainnet,
                &[Some((&holder, 1)), None]
            )
            .is_err()
        );
        let reason = tx.borrow_execution_deferral().unwrap();
        assert!(matches!(
            reason.allocation_refusal(),
            Some(AllocationRefusal::Capacity { .. })
        ));
        drop(reason);
        drop(held);
        assert_eq!(budget.reserved_bytes(), baseline);
    }
    #[test]
    fn complete_release_inputs_refuse_without_refunding_an_admitted_prefix() {
        use iroha_allocation::release::ReleaseRegistration;
        use std::task::{Context, Poll, Waker};
        let _fixture_retirement_pin = crossbeam_epoch::pin();
        let holder = authority(1);
        let recipient = authority(9);
        let state = funded_xor_state(&holder, 10_000_000_000);
        let before_state = crate::snapshot::canonical_state_snapshot_bytes(&state);
        let mut block = state.block(header(1));
        {
            let mut setup = block.transaction();
            create_route_escrows(&mut setup).unwrap();
            setup.apply();
        }
        let mut tx = block.transaction();
        let network = SccpNetworkV1::EthereumMainnet;
        let credits = [Some((&holder, 123)), Some((&recipient, u128::MAX - 123))];
        let expected = expected_bytes();
        let budget = tx
            .world
            .sccp_committee_generations
            .allocation_budget()
            .clone();
        let baseline = budget.reserved_bytes();
        let held = budget
            .try_reserve_bytes(budget.limit_bytes() - baseline - expected + 1)
            .unwrap();
        let occupied = budget.reserved_bytes();
        let peak_before = budget.peak_reserved_bytes();
        let watch = AllocationBudget::new(ReleaseRegistration::allocation_layout().size());
        let mut registration = crate::unit_test_support::release_registration(&watch);
        registration.bind_thread(std::thread::current());
        assert!(PreparedReleases::new(&tx, network, &credits).is_err());
        assert!(tx.is_execution_deferred());
        let original = tx.take_execution_deferral().unwrap();
        let Some(AllocationRefusal::Capacity {
            requested_bytes,
            release,
            ..
        }) = original.allocation_refusal()
        else {
            panic!("retain the actual original aggregate admission refusal");
        };
        assert_eq!(
            registration.poll_wait(release, &mut Context::from_waker(Waker::noop())),
            Poll::Pending,
            "SCCP input preparation must not satisfy its own original release wait"
        );
        assert_eq!(*requested_bytes, expected);
        assert_eq!(budget.reserved_bytes(), occupied);
        assert_eq!(
            budget.peak_reserved_bytes(),
            peak_before,
            "no input prefix may be admitted before complete demand"
        );
        let foreign = AllocationBudget::new(expected);
        drop(foreign.try_reserve_bytes(expected).unwrap());
        assert_eq!(
            registration.poll_wait(release, &mut Context::from_waker(Waker::noop())),
            Poll::Pending
        );
        assert!(tx.world.account(&recipient).is_err());
        drop(held);
        assert_eq!(
            registration.poll_wait(release, &mut Context::from_waker(Waker::noop())),
            Poll::Ready(())
        );
        // Abandon the refused transaction. The fresh transaction borrows the
        // same original State pool and its earlier separately applied route.
        drop(tx);
        let retry = block.transaction();
        let before_retry = budget.reserved_bytes();
        let prepared = PreparedReleases::new(&retry, network, &credits)
            .unwrap()
            .unwrap();
        assert_eq!(budget.reserved_bytes(), before_retry + expected);
        assert!(
            prepared
                .credits
                .iter()
                .flatten()
                .all(|(_, amount, cumulative)| amount.belongs_to(&budget)
                    && cumulative.belongs_to(&budget))
        );
        assert!(!retry.is_execution_deferred());
        drop(prepared);
        assert_eq!(budget.reserved_bytes(), before_retry);
        drop(retry);
        drop(block);
        assert_eq!(
            crate::snapshot::canonical_state_snapshot_bytes(&state),
            before_state
        );
    }

    #[test]
    fn late_quantity_physical_refusal_keeps_original_layout_and_retires_all_inputs() {
        let _fixture_retirement_pin = crossbeam_epoch::pin();
        let holder = authority(1);
        let recipient = authority(9);
        let state = funded_xor_state(&holder, 10_000_000_000);
        let mut block = state.block(header(1));
        let mut tx = block.transaction();
        create_route_escrows(&mut tx).unwrap();
        let mut total =
            QuantityAccumulator::from_scaled_u128(u128::MAX - 1, SCCP_ASSET_SCALE).unwrap();
        let addend = total;
        total.try_add_accumulator(&addend).unwrap();
        let layout = total.admission_layout().unwrap();
        assert_ne!(
            layout,
            QuantityAccumulator::from_scaled_u128(u128::MAX - 1, SCCP_ASSET_SCALE)
                .unwrap()
                .admission_layout()
                .unwrap()
        );
        let budget = tx
            .world
            .sccp_committee_generations
            .allocation_budget()
            .clone();
        let baseline = budget.reserved_bytes();
        // The three earlier inline-input quantities have a distinct layout.
        let (result, refused) = crate::test_allocations::refuse_one_layout_during(layout, || {
            PreparedReleases::new(
                &tx,
                SccpNetworkV1::EthereumMainnet,
                &[
                    Some((&holder, u128::MAX - 1)),
                    Some((&recipient, u128::MAX - 1)),
                ],
            )
        });
        assert!(
            refused,
            "the final cumulative quantity reaches its physical allocation"
        );
        assert!(matches!(result, Err((1, _))));
        let original = tx.borrow_execution_deferral().unwrap();
        let error = original
            .allocator_refusal()
            .expect("exact original physical quantity refusal");
        assert!(
            matches!(error.buffer_from_charge_error(), Some(iroha_allocation::ChargedBufferFromChargeError::Allocator { layout: actual }) if *actual == layout)
        );
        assert!(original.allocation_refusal().is_none());
        assert_eq!(budget.reserved_bytes(), baseline);
    }

    #[test]
    fn quantity_constructor_preserves_foreign_short_and_overflow_ownership() {
        let _fixture_retirement_pin = crossbeam_epoch::pin();
        let holder = authority(1);
        let state = funded_xor_state(&holder, 10_000_000_000);
        let mut block = state.block(header(1));
        let value = QuantityAccumulator::from_scaled_u128(123, SCCP_ASSET_SCALE).unwrap();
        let bytes = value.admission_layout().unwrap().size();
        assert!(bytes > 0);
        let foreign = AllocationBudget::new(bytes);
        for substituted in [true, false] {
            let tx = block.transaction();
            let mut reservation = if substituted {
                foreign.try_reserve_bytes(bytes).unwrap()
            } else {
                reserve_preflight(&tx, bytes - 1).unwrap()
            };
            let before = reservation.remaining_bytes();
            assert!(materialize_quantity(&tx, value, &mut reservation).is_err());
            assert_eq!(reservation.remaining_bytes(), before);
            assert!(tx.is_execution_deferred());
            drop(reservation);
            assert_eq!(foreign.reserved_bytes(), 0);
        }
        let tx = block.transaction();
        let mut overflow = usize::MAX;
        assert!(add_preflight_demand(&tx, &mut overflow, 1).is_err());
        assert_eq!(overflow, usize::MAX);
    }
}
