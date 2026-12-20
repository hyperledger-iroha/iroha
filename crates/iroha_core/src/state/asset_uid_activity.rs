//! Purpose-aware native UID calendar accounting.

use super::*;

/// Internal source provenance selected by the sealed numeric movement kernel.
/// This is never an instruction argument or a contract-selectable exemption.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MovementActivity {
    /// Owner payment or first funding of a native reserve: consume both ceilings.
    Payment,
    /// Exact FI-attested and owner-approved off-ramp: consume gross outgoing only.
    LinkedFi,
    /// Existing payer reserve already charged at funding: consume neither again.
    RetainedCustody,
}

/// Calendar state stays inline until the actual movement needs encoded writes.
pub(super) struct Activity {
    key: super::super::asset_context_keys::UidKey,
    definition: AssetDefinitionId,
    uid: [u8; 32],
    window: AssetUidDailyWindowV1,
    day: u64,
    spending: QuantityAccumulator,
    outgoing: QuantityAccumulator,
}

impl Activity {
    pub(super) fn encode(
        &self,
        world: &WorldTransaction<'_, '_>,
    ) -> Result<(StatePath, Vec<u8>), Error> {
        use iroha_primitives::bigint::BigIntAdmissionCloneError;
        let refusal = |error| match error {
            BigIntAdmissionCloneError::Allocator { requested_bytes } => {
                allocation_error(world, ChargedBufferError::Allocator { requested_bytes })
            }
            _ => world.attempt_error_to_instruction_error(
                crate::execution_attempt::ExecutionAttemptError::Deferred(
                    ivm::error::ExecutionDeferral::LocalInvariantViolation.into(),
                ),
            ),
        };
        // The two exact temporary magnitudes drop before their reservation. Returned
        // State writes remain with the ordinary publication owner.
        let _digits = world
            .sccp_committee_generations
            .allocation_budget()
            .try_reserve_layouts([
                self.spending.admission_layout().map_err(refusal)?,
                self.outgoing.admission_layout().map_err(refusal)?,
            ])
            .map_err(|error| allocation_error(world, error.into()))?;
        let value = AssetUidUsageV1 {
            asset_definition_id: self.definition.clone(),
            uid: self.uid,
            daily_window: self.window,
            day_start_ms: self.day,
            spend_amount: self.spending.try_into_quantity().map_err(refusal)?,
            outgoing_amount: self.outgoing.try_into_quantity().map_err(refusal)?,
        };
        Ok((path(self.key.as_ref()), encode(&value)?))
    }
}

/// Accumulate each source debit once in a complete native movement occurrence.
pub(super) fn charge_activity(
    world: &WorldTransaction<'_, '_>,
    movement: &Movement<'_>,
    now_ms: u64,
    activities: &mut ChargedBuffer<Activity>,
) -> Result<(), Error> {
    if movement.activity == MovementActivity::RetainedCustody {
        return Ok(());
    }
    let Some(policy) = member_policy_with_owner(
        world,
        movement.source.definition(),
        movement.source.account(),
        world,
    )?
    else {
        return Ok(());
    };
    let day = policy.daily_window.day_start_ms(now_ms).map_err(reject)?;
    let key = uid_usage_text(&policy.asset_definition_id, &policy.uid, day);
    let index = match activities
        .as_slice()
        .binary_search_by(|row| row.key.as_ref().cmp(key.as_ref()))
    {
        Ok(index) => index,
        Err(index) => {
            let (spending, outgoing) = match world.smart_contract_state().get(key.as_ref()) {
                None => (QuantityAccumulator::zero(), QuantityAccumulator::zero()),
                Some(bytes) => {
                    let row = decode_admitted(world, bytes, AllocatedAssetUidUsageV1::decode)?;
                    if row.spend_amount.get() > row.outgoing_amount.get()
                        || row.asset_definition_id != policy.asset_definition_id
                        || row.uid != policy.uid
                        || row.daily_window != policy.daily_window
                        || row.day_start_ms != day
                    {
                        return Err(reject("asset UID activity differs from its canonical key"));
                    }
                    (
                        QuantityAccumulator::from_quantity(row.spend_amount.get()),
                        QuantityAccumulator::from_quantity(row.outgoing_amount.get()),
                    )
                }
            };
            activities.insert_reserved(
                index,
                Activity {
                    key,
                    definition: policy.asset_definition_id.clone(),
                    uid: policy.uid,
                    window: policy.daily_window,
                    day,
                    spending,
                    outgoing,
                },
            );
            index
        }
    };
    let current = &mut activities.as_mut_slice()[index];
    current
        .outgoing
        .try_add(movement.amount)
        .map_err(|_| MathError::Overflow)?;
    if policy
        .daily_outgoing_limit
        .as_ref()
        .is_some_and(|limit| current.outgoing.cmp_quantity(limit.get()).is_gt())
    {
        return Err(Error::AssetTransferAdmission(
            AssetTransferAdmissionError::PolicyRejected(
                "identity-wide asset calendar daily outgoing limit exceeded".into(),
            ),
        ));
    }
    if movement.activity == MovementActivity::Payment {
        current
            .spending
            .try_add(movement.amount)
            .map_err(|_| MathError::Overflow)?;
        if policy
            .daily_spend_limit
            .as_ref()
            .is_some_and(|limit| current.spending.cmp_quantity(limit.get()).is_gt())
        {
            return Err(Error::AssetTransferAdmission(
                AssetTransferAdmissionError::PolicyRejected(
                    "identity-wide asset calendar daily spending limit exceeded".into(),
                ),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn sccp_uid_calendar_encode_keeps_original_digit_charges_through_both_amounts() {
    use crate::smartcontracts::isi::sccp::test_support::{blank_state, header};
    let _pin = crossbeam_epoch::pin();
    let expected = AssetUidUsageV1 {
        asset_definition_id: iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id(),
        uid: [3; 32],
        daily_window: AssetUidDailyWindowV1::UtcDay,
        day_start_ms: 0,
        spend_amount: 3_u32.into(),
        outgoing_amount: 5_u32.into(),
    };
    let row = Activity {
        key: uid_usage_text(&expected.asset_definition_id, &expected.uid, 0),
        definition: expected.asset_definition_id.clone(),
        uid: expected.uid,
        window: expected.daily_window,
        day: 0,
        spending: QuantityAccumulator::from_quantity(&expected.spend_amount),
        outgoing: QuantityAccumulator::from_quantity(&expected.outgoing_amount),
    };
    let layout = row.spending.admission_layout().unwrap();
    assert_eq!(layout, row.outgoing.admission_layout().unwrap());
    let state = blank_state();
    let mut block = state.block(header(2));
    for occurrence in 0..2 {
        let tx = block.transaction();
        let world = tx.world();
        let pool = world.sccp_committee_generations.allocation_budget();
        let baseline = pool.reserved_bytes();
        let (result, refused) =
            crate::test_allocations::refuse_layout_occurrence_during(layout, occurrence, || {
                row.encode(world)
            });
        assert!(refused && result.is_err());
        let reason = tx.borrow_execution_deferral().unwrap();
        assert!(reason.allocator_refusal().is_some());
        assert!(reason.allocation_refusal().is_none());
        assert_eq!(pool.reserved_bytes(), baseline);
    }
    let tx = block.transaction();
    let pool = tx.world().sccp_committee_generations.allocation_budget();
    let baseline = pool.reserved_bytes();
    let (key, bytes) = row.encode(tx.world()).unwrap();
    assert_eq!(
        key,
        usage_key(&expected.asset_definition_id, &expected.uid, 0)
    );
    assert_eq!(bytes, encode(&expected).unwrap());
    assert_eq!(pool.reserved_bytes(), baseline);
    assert!(!tx.is_execution_deferred());
}
