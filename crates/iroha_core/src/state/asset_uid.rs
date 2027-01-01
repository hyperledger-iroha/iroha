//! Native UID state in the existing consensus state map.
//!
//! The existing `World` map is reused, but the persisted UID policy and usage
//! payload layouts change with purpose-aware counters. Retained-history replay
//! and snapshot restoration require qualification against the current layout;
//! no retired-layout decoder is provided. Policy and membership are owner-written;
//! generic contract state access cannot write these roots.
use super::asset_context_keys::{uid_policy_text, uid_usage_text};
use super::*;
use iroha_allocation::{AllocationBudget, AllocationCharge, ChargedBuffer, ChargedBufferError};
use iroha_data_model::asset::uid::{
    AllocatedAssetUidPolicyV1, AllocatedAssetUidUsageV1, AssetUidDailyWindowV1,
};
use iroha_data_model::{
    asset::{
        AssetBalanceScope,
        uid::{AssetUidBindingV1, AssetUidPolicyV1, AssetUidUsageV1},
    },
    isi::error::{AssetTransferAdmissionError, InstructionExecutionError, MathError},
};
use iroha_primitives::numeric::{Quantity, QuantityAccumulator};

#[path = "asset_uid/wallet_holdings.rs"]
pub mod wallet_holdings;

#[path = "asset_uid/binding_custody.rs"]
pub mod binding_custody;

pub const POLICY_ROOT: &str = "asset_uid_policy_v1/";
pub const BINDING_ROOT: &str = "asset_uid_binding_v1/";
pub const USAGE_ROOT: &str = "asset_uid_usage_v1/";
type Error = InstructionExecutionError;

#[cfg(test)]
mod sccp_decode_tests {
    use super::*;
    use crate::smartcontracts::isi::sccp::test_support::{authority, blank_state, header};
    use iroha_data_model::asset::uid::AssetUidDailyWindowV1;

    fn check_original_decode_owner<T>(value: &T)
    where
        T: norito::NoritoSerialize,
        for<'de> T: norito::NoritoDeserialize<'de>,
    {
        let state = blank_state();
        let mut block = state.block(header(2));
        let tx = block.transaction();
        let bytes = encode(value).unwrap();
        assert!(decode_with_owner::<T>(Some(&tx.world), &bytes).is_ok());
        assert!(decode_with_owner::<T>(Some(&tx.world), &bytes[..bytes.len() / 2]).is_err());
        assert!(
            !tx.is_execution_deferred(),
            "malformed policy is not a local failure"
        );
        let result =
            norito::with_decode_limits_scope(norito::DecodeLimits::new(0, 0, 0, 0, 0), || {
                decode_with_owner::<T>(Some(&tx.world), &bytes)
            });
        assert!(result.is_err());
        assert!(tx.is_execution_deferred());
        assert!(
            tx.borrow_execution_deferral()
                .unwrap()
                .decode_refusal()
                .is_some()
        );
    }

    #[test]
    fn binding_roster_and_usage_keep_decoder_refusals_separate_from_malformed_state() {
        let account = authority(1);
        let definition = iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id();
        check_original_decode_owner(&AssetUidBindingV1 {
            asset_definition_id: definition.clone(),
            account_id: account.clone(),
            uid: [7; 32],
        });
        check_original_decode_owner(&AssetUidPolicyV1 {
            asset_definition_id: definition.clone(),
            uid: [7; 32],
            revision: 1,
            accounts: BTreeSet::from([account]),
            holding_limit: Some(10_u32.into()),
            daily_window: AssetUidDailyWindowV1::UtcDay,
            daily_spend_limit: Some(5_u32.into()),
            daily_outgoing_limit: Some(7_u32.into()),
        });
        check_original_decode_owner(&AssetUidUsageV1 {
            asset_definition_id: definition,
            uid: [7; 32],
            daily_window: AssetUidDailyWindowV1::UtcDay,
            day_start_ms: 0,
            spend_amount: 2_u32.into(),
            outgoing_amount: 3_u32.into(),
        });
    }

    fn policy_control_fixture() -> AssetUidPolicyV1 {
        AssetUidPolicyV1 {
            asset_definition_id: iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id(
            ),
            uid: [7; 32],
            revision: 1,
            accounts: BTreeSet::from([authority(1)]),
            holding_limit: None,
            daily_window: AssetUidDailyWindowV1::UtcDay,
            daily_spend_limit: None,
            daily_outgoing_limit: None,
        }
    }

    #[test]
    fn sccp_policy_controls_wait_only_for_original_pool_and_retry_after_release() {
        use std::{
            future::Future,
            pin::Pin,
            task::{Context, Poll, Waker},
        };
        let _fixture_retirement_pin = crossbeam_epoch::pin();
        let state = blank_state();
        let mut block = state.block(header(2));
        let tx = block.transaction();
        let bytes = encode(&policy_control_fixture()).unwrap();
        let budget = tx
            .world
            .sccp_committee_generations
            .allocation_budget()
            .clone();
        let mut registration = crate::unit_test_support::release_registration(&budget);
        // This test retains the World writer while observing returned capacity.
        // Native thread waits can observe credits before arbitrary task callbacks
        // are released with that writer's physical guards.
        registration.bind_thread(std::thread::current());
        let baseline = budget.reserved_bytes();
        let held = budget
            .try_reserve_bytes(budget.limit_bytes() - baseline)
            .unwrap();
        let foreign = iroha_allocation::AllocationBudget::new(budget.limit_bytes());
        let foreign_held = foreign.try_reserve_bytes(1).unwrap();

        // Header rejection has precedence over control admission, even with no pool capacity.
        assert!(decode_with_owner::<AssetUidPolicyV1>(Some(&tx.world), &bytes[..4]).is_err());
        assert!(
            decode_admitted(tx.world(), &bytes[..4], AllocatedAssetUidPolicyV1::decode).is_err()
        );
        assert!(!tx.is_execution_deferred());
        assert!(
            decode_admitted(tx.world(), &bytes, AllocatedAssetUidPolicyV1::decode).is_err(),
            "HC974 policy decoder controls must refuse on the original exhausted pool"
        );
        let reason = tx.borrow_execution_deferral().unwrap();
        let Some(iroha_allocation::AllocationRefusal::Capacity {
            requested_bytes,
            release,
            ..
        }) = reason.allocation_refusal()
        else {
            panic!("control admission must retain its original capacity refusal");
        };
        assert_eq!(
            *requested_bytes,
            norito::PreparedCanonicalDecode::allocation_layouts()
                .iter()
                .map(std::alloc::Layout::size)
                .sum::<usize>()
        );
        let mut wait = release.clone().wait_for_release(&mut registration);
        let mut context = Context::from_waker(Waker::noop());
        assert_eq!(Pin::new(&mut wait).poll(&mut context), Poll::Pending);
        drop(foreign_held);
        assert_eq!(Pin::new(&mut wait).poll(&mut context), Poll::Pending);
        drop(held);
        assert_eq!(Pin::new(&mut wait).poll(&mut context), Poll::Ready(()));
        drop(wait);
        drop(reason);
        assert_eq!(budget.reserved_bytes(), baseline);
        drop(tx);
        let tx = block.transaction();
        let retry_baseline = budget.reserved_bytes();
        let policy =
            decode_admitted(tx.world(), &bytes, AllocatedAssetUidPolicyV1::decode).unwrap();
        assert!(policy.contains(&authority(1)));
        assert!(budget.reserved_bytes() > retry_baseline);
        drop(policy);
        assert_eq!(
            decode_with_owner::<AssetUidPolicyV1>(Some(&tx.world), &bytes).unwrap(),
            policy_control_fixture()
        );
        assert_eq!(budget.reserved_bytes(), retry_baseline);
        assert!(!tx.is_execution_deferred());
    }

    #[test]
    fn sccp_uid_shared_workspace_charges_the_roster_and_rejects_foreign_controls() {
        let _pin = crossbeam_epoch::pin();
        let policy = policy_control_fixture();
        let bytes = encode(&policy).unwrap();
        for foreign in [false, true] {
            let state = blank_state();
            let mut block = state.block(header(2));
            let pool = block
                .world
                .sccp_committee_generations
                .allocation_budget()
                .clone();
            let other = iroha_allocation::AllocationBudget::new(pool.limit_bytes());
            block.world.policy_decode_controls = Some(
                crate::execution_attempt::PolicyDecodeControls::try_new(if foreign {
                    &other
                } else {
                    &pool
                })
                .unwrap(),
            );
            let tx = block.transaction();
            let baseline = pool.reserved_bytes();
            if !foreign {
                let row =
                    decode_admitted(tx.world(), &bytes, AllocatedAssetUidPolicyV1::decode).unwrap();
                assert!(pool.reserved_bytes() > baseline);
                assert!(row.contains(&authority(1)));
                drop(row);
                assert_eq!(pool.reserved_bytes(), baseline);
            }
            let held = pool
                .try_reserve_bytes(pool.limit_bytes() - baseline)
                .unwrap();
            assert!(
                decode_admitted(tx.world(), &bytes, AllocatedAssetUidPolicyV1::decode).is_err()
            );
            let reason = tx
                .borrow_execution_deferral()
                .expect("a local graph refusal defers the transaction");
            assert_eq!(reason.allocation_refusal().is_none(), foreign);
            assert!(reason.allocator_refusal().is_none());
            assert_eq!(pool.reserved_bytes(), pool.limit_bytes());
            drop(held);
        }
    }

    #[test]
    fn sccp_uid_custody_lookup_is_inline_and_scratch_refuses_before_writes() {
        let _pin = crossbeam_epoch::pin();
        let definition = policy_control_fixture().asset_definition_id;
        let source = AssetId::new(definition.clone(), authority(1));
        let destination = AssetId::new(definition.clone(), authority(2));
        let amount = Quantity::from(1_u32);
        let movements = [Movement {
            source: &source,
            destination: &destination,
            amount: &amount,
            activity: MovementActivity::Payment,
        }];
        let state = blank_state();
        let mut block = state.block(header(2));
        let tx = block.transaction();
        let world = tx.world();
        let pool = world.sccp_committee_generations.allocation_budget();
        let empty = Balances::new(0, pool).unwrap();
        let held = pool
            .try_reserve_bytes(pool.limit_bytes() - pool.reserved_bytes())
            .unwrap();
        assert_eq!(
            custody_balance(world, &empty, &definition, source.account()),
            QuantityAccumulator::zero()
        );
        assert!(!tx.is_execution_deferred());
        assert!(precheck_movements(&tx, &movements, 1000).is_err());
        let expected = std::alloc::Layout::array::<(&AssetId, QuantityAccumulator)>(2)
            .unwrap()
            .size();
        let reason = tx
            .borrow_execution_deferral()
            .expect("a local scratch refusal defers the transaction");
        assert!(
            matches!(reason.allocation_refusal(), Some(iroha_allocation::AllocationRefusal::Capacity {
                requested_bytes, ..
            }) if *requested_bytes == expected)
        );
        assert_eq!(pool.reserved_bytes(), pool.limit_bytes());
        drop(held);
    }

    #[test]
    fn singleton_uid_scratch_keeps_both_layouts_admitted_until_release() {
        let balances = std::mem::size_of::<[(&AssetId, QuantityAccumulator); 2]>();
        let calendar = std::mem::size_of::<activity::Activity>();
        let budget = AllocationBudget::new(balances + calendar);
        let held = budget.try_reserve_bytes(1).unwrap();
        let first = Balances::new(2, &budget).unwrap();
        assert!(matches!(&first, MovementRows::Inline { .. }));
        assert_eq!(budget.reserved_bytes(), balances + 1);
        assert!(matches!(
            Activities::new(1, &budget),
            Err(ChargedBufferError::Admission(iroha_allocation::AllocationRefusal::Capacity {
                requested_bytes, ..
            })) if requested_bytes == calendar
        ));
        drop(held);
        let second = Activities::new(1, &budget).unwrap();
        assert!(matches!(&second, MovementRows::Inline { .. }));
        assert_eq!(budget.reserved_bytes(), balances + calendar);
        drop(first);
        assert_eq!(budget.reserved_bytes(), calendar);
        drop(second);
        assert_eq!(budget.reserved_bytes(), 0);
    }

    #[test]
    fn sccp_uid_calendar_scratch_physical_refusal_retires_balance_owners() {
        let _pin = crossbeam_epoch::pin();
        let state = blank_state();
        let mut block = state.block(header(2));
        let tx = block.transaction();
        let id = AssetId::new(policy_control_fixture().asset_definition_id, authority(1));
        let amount = Quantity::from(1_u32);
        let leg = || Movement {
            source: &id,
            destination: &id,
            amount: &amount,
            activity: MovementActivity::Payment,
        };
        let movements = [leg(), leg()];
        let pool = tx.world().sccp_committee_generations.allocation_budget();
        let baseline = pool.reserved_bytes();
        let (result, refused) = crate::test_allocations::refuse_layout_occurrence_during(
            std::alloc::Layout::array::<activity::Activity>(2).unwrap(),
            0,
            || precheck_movements(&tx, &movements, 0),
        );
        assert!(refused && result.is_err());
        let reason = tx.borrow_execution_deferral().unwrap();
        assert!(reason.allocator_refusal().is_some());
        assert!(reason.allocation_refusal().is_none());
        assert_eq!(pool.reserved_bytes(), baseline);
    }

    #[test]
    fn sccp_policy_first_and_second_control_allocator_refusals_refund_original_pool() {
        let _fixture_retirement_pin = crossbeam_epoch::pin();
        let bytes = encode(&policy_control_fixture()).unwrap();
        let layout = norito::PreparedCanonicalDecode::allocation_layouts()[0];
        for occurrence in 0..2 {
            let state = blank_state();
            let mut block = state.block(header(2));
            let tx = block.transaction();
            let budget = tx
                .world
                .sccp_committee_generations
                .allocation_budget()
                .clone();
            let baseline = budget.reserved_bytes();
            let (result, refused) = crate::test_allocations::refuse_layout_occurrence_during(
                layout,
                occurrence,
                || decode_admitted(tx.world(), &bytes, AllocatedAssetUidPolicyV1::decode),
            );
            assert!(
                refused,
                "selected canonical control must reach the native allocator"
            );
            assert!(result.is_err());
            let reason = tx.borrow_execution_deferral().unwrap();
            assert!(reason.allocator_refusal().is_some());
            assert!(
                reason.allocation_refusal().is_none(),
                "physical failure has no invented pool wait"
            );
            assert!(reason.decode_refusal().is_none());
            assert_eq!(
                budget.reserved_bytes(),
                baseline,
                "partial controls must refund after destruction"
            );
        }
    }
}

fn reject(message: impl Into<String>) -> Error {
    Error::InvariantViolation(message.into().into())
}

fn digest(definition: &AssetDefinitionId) -> String {
    hex::encode(super::canonical_text_digest::definition(definition).as_ref())
}

fn path(value: &str) -> StatePath {
    value.parse().expect("fixed native asset UID path is valid")
}

pub fn policy_key(definition: &AssetDefinitionId, uid: &[u8; 32]) -> StatePath {
    super::asset_context_keys::uid_policy_native(definition, uid)
}
pub fn binding_key(definition: &AssetDefinitionId, account: &AccountId) -> StatePath {
    super::asset_context_keys::uid_binding_native(definition, account)
}

#[cfg(test)]
#[test]
fn uid_keys_keep_the_original_identifier_text_digest_spelling() {
    use iroha_test_samples::ALICE_ID;
    let definition = AssetDefinitionId::derive_from_components(
        iroha_model_base::domain::DomainId::try_new("retail", "bank").expect("test domain"),
        "kina".parse().expect("asset name"),
    );
    let text_digest = |text: String| hex::encode(Hash::new(text.as_bytes()).as_ref());
    let d = text_digest(definition.to_string());
    let a = text_digest(ALICE_ID.to_string());
    for _repeat in 0..2 {
        assert_eq!(
            usage_key(&definition, &[3; 32], 11),
            path(&format!("{USAGE_ROOT}{d}/{}/11", hex::encode([3_u8; 32])))
        );
        assert_eq!(
            binding_key(&definition, &ALICE_ID),
            path(&format!("{BINDING_ROOT}{d}/{a}"))
        );
    }
}

pub fn usage_key(definition: &AssetDefinitionId, uid: &[u8; 32], day: u64) -> StatePath {
    path(uid_usage_text(definition, uid, day).as_ref())
}

fn decode<T>(bytes: &[u8]) -> Result<T, Error>
where
    T: norito::NoritoSerialize,
    for<'de> T: norito::NoritoDeserialize<'de>,
{
    decode_with_owner(None, bytes)
}

fn decode_with_owner<T>(owner: Option<&WorldTransaction<'_, '_>>, bytes: &[u8]) -> Result<T, Error>
where
    T: norito::NoritoSerialize,
    for<'de> T: norito::NoritoDeserialize<'de>,
{
    crate::execution_attempt::canonical_policy_decode(
        owner,
        bytes,
        norito::canonical_decode_limits(bytes.len()),
    )
    .map_err(|error| {
        let rejected = |error: norito::CanonicalDecodeControlError| {
            reject(format!("invalid asset UID state: {error}"))
        };
        match owner {
            Some(owner) => owner.attempt_error_to_instruction_error(
                crate::execution_attempt::canonical_decode_control_attempt_error(error, rejected),
            ),
            None => rejected(error),
        }
    })
}

pub fn encode<T: norito::NoritoSerialize>(value: &T) -> Result<Vec<u8>, Error> {
    norito::encode_canonical(value)
        .map_err(|e| reject(format!("cannot encode asset UID state: {e}")))
}

pub fn policy(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
    uid: &[u8; 32],
) -> Result<Option<AssetUidPolicyV1>, Error> {
    let Some(bytes) = world
        .smart_contract_state()
        .get(&policy_key(definition, uid))
    else {
        return Ok(None);
    };
    let value: AssetUidPolicyV1 = decode(bytes)?;
    value.validate_shape().map_err(reject)?;
    if &value.asset_definition_id != definition || &value.uid != uid {
        return Err(reject("asset UID policy differs from its canonical key"));
    }
    Ok(Some(value))
}

pub fn binding(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
    account: &AccountId,
) -> Result<Option<AssetUidBindingV1>, Error> {
    binding_with_owner(world, definition, account, None)
}

/// Read a membership without losing the transaction's local decode refusal.
pub(crate) fn binding_with_owner(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
    account: &AccountId,
    owner: Option<&WorldTransaction<'_, '_>>,
) -> Result<Option<AssetUidBindingV1>, Error> {
    let Some(bytes) = world
        .smart_contract_state()
        .get(&binding_key(definition, account))
    else {
        return Ok(None);
    };
    let value: AssetUidBindingV1 = decode_with_owner(owner, bytes)?;
    validate_binding(&value, definition, account)?;
    Ok(Some(value))
}

fn validate_binding(
    value: &AssetUidBindingV1,
    definition: &AssetDefinitionId,
    account: &AccountId,
) -> Result<[u8; 32], Error> {
    if &value.asset_definition_id != definition
        || &value.account_id != account
        || value.uid == [0; 32]
    {
        return Err(reject(
            "asset UID membership differs from its canonical key",
        ));
    }
    Ok(value.uid)
}

pub fn member_policy(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
    account: &AccountId,
) -> Result<Option<AssetUidPolicyV1>, Error> {
    let Some(binding) = binding(world, definition, account)? else {
        return Ok(None);
    };
    let policy = policy(world, definition, &binding.uid)?
        .ok_or_else(|| reject("asset UID membership has no policy"))?;
    if !policy.accounts.contains(account) {
        return Err(reject("asset UID membership is absent from policy roster"));
    }
    Ok(Some(policy))
}

pub(super) fn decode_admitted<T>(
    owner: &WorldTransaction<'_, '_>,
    bytes: &[u8],
    decode: impl FnOnce(
        &[u8],
        &iroha_allocation::AllocationBudget,
        Option<&mut norito::core::PreparedDecodeWorkspace>,
    ) -> Result<
        T,
        norito::core::OwnedPreparedDecodeError<
            iroha_data_model::asset::uid::AssetUidBindingDecodeError,
        >,
    >,
) -> Result<T, Error> {
    let pool = &crate::execution_attempt::policy_decode_pool(owner);
    let result = if let Some(controls) = owner.policy_decode_controls.as_ref() {
        controls.with_workspace(|workspace| decode(bytes, pool, Some(workspace)), pool)
    } else {
        decode(bytes, pool, None)
    };
    result.map_err(|error| {
        owner.attempt_error_to_instruction_error(binding_custody::decode_attempt(error))
    })
}

/// Transaction reads keep roster storage and quantity digits with the original pool.
pub(super) fn member_policy_with_owner(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
    account: &AccountId,
    owner: &WorldTransaction<'_, '_>,
) -> Result<Option<AllocatedAssetUidPolicyV1>, Error> {
    let Some(uid) =
        binding_custody::binding_uid_with_owner(world, definition, account, Some(owner))?
    else {
        return Ok(None);
    };
    let key = uid_policy_text(definition, &uid);
    let bytes = world
        .smart_contract_state()
        .get(key.as_ref())
        .ok_or_else(|| reject("asset UID membership has no policy"))?;
    let policy = decode_admitted(owner, bytes, AllocatedAssetUidPolicyV1::decode)?;
    policy.validate_shape().map_err(reject)?;
    if &policy.asset_definition_id != definition || policy.uid != uid {
        return Err(reject("asset UID policy differs from its canonical key"));
    }
    if !policy.contains(account) {
        return Err(reject("asset UID membership is absent from policy roster"));
    }
    Ok(Some(policy))
}

/// Resolve beneficial ownership of retained native custody to its payer.
fn beneficial_policy<T>(
    world: &impl WorldReadOnly,
    id: &AssetId,
    read: impl Fn(&AccountId) -> Result<Option<T>, Error>,
) -> Result<Option<T>, Error> {
    if let Some(value) = read(id.account())? {
        return Ok(Some(value));
    }
    let escrows = world.asset_escrows();
    if escrows.is_empty() {
        return Ok(None);
    }
    for (_, escrow) in escrows.iter() {
        if escrow.asset_definition == *id.definition()
            && escrow.custody == *id.account()
            && !escrow.remaining_amount.is_zero()
        {
            return read(&escrow.seller);
        }
    }
    Ok(None)
}

fn balance(
    world: &impl WorldReadOnly,
    overrides: &BTreeMap<AssetId, Quantity>,
    id: &AssetId,
) -> Quantity {
    overrides.get(id).cloned().unwrap_or_else(|| {
        world
            .assets()
            .get(id)
            .map_or_else(Quantity::zero, |value| value.as_ref().clone())
    })
}

/// Sum exact member balances and retained payer-owned native escrow reserves.
/// Custody balances, rather than a pending record mutation, determine the amount
/// during release/refund. Thus returning funds to the payer has zero net effect.
pub fn holdings(
    world: &impl WorldReadOnly,
    policy: &AssetUidPolicyV1,
    overrides: &BTreeMap<AssetId, Quantity>,
) -> Result<Quantity, Error> {
    let mut total = Quantity::zero();
    for account in &policy.accounts {
        let id = AssetId::new(policy.asset_definition_id.clone(), account.clone());
        total = total
            .checked_add(&balance(world, overrides, &id))
            .map_err(|_| MathError::Overflow)?;
        for escrow_id in
            super::range_bounds::index_members(world.asset_escrows_by_seller(), account)
        {
            let escrow = world
                .asset_escrows()
                .get(escrow_id)
                .ok_or_else(|| reject("asset UID escrow index is inconsistent"))?;
            if escrow.asset_definition == policy.asset_definition_id
                && !escrow.remaining_amount.is_zero()
            {
                let id = AssetId::new(policy.asset_definition_id.clone(), escrow.custody.clone());
                total = total
                    .checked_add(&balance(world, overrides, &id))
                    .map_err(|_| MathError::Overflow)?;
            }
        }
    }
    Ok(total)
}

pub fn check_holdings(
    world: &impl WorldReadOnly,
    policy: &AssetUidPolicyV1,
    overrides: &BTreeMap<AssetId, Quantity>,
) -> Result<(), Error> {
    if let Some(limit) = &policy.holding_limit {
        let total = holdings(world, policy, overrides)?;
        // A policy reduction can leave existing holdings above its new cap.
        // Only an increase is refused: spending, same-UID moves and refunds
        // must remain possible without inventing receiving headroom.
        if total > *limit && total > holdings(world, policy, &BTreeMap::new())? {
            return Err(Error::AssetTransferAdmission(
                AssetTransferAdmissionError::HoldingLimitExceeded(
                    format!("identity-wide asset holding {total} exceeds {limit}").into(),
                ),
            ));
        }
    }
    Ok(())
}

/// Mint/other direct credit must use aggregate headroom, even outside Transfer.
pub fn check_credit(
    world: &impl WorldReadOnly,
    id: &AssetId,
    candidate: &Quantity,
) -> Result<(), Error> {
    super::asset_uid_enrollment::require_active_beneficial(world, id)?;
    if let Some(policy) = beneficial_policy(world, id, |account| {
        member_policy(world, id.definition(), account)
    })? {
        if id.scope() != &AssetBalanceScope::Global {
            return Err(reject("asset UID policy requires exact Global balances"));
        }
        check_holdings(
            world,
            &policy,
            &BTreeMap::from([(id.clone(), candidate.clone())]),
        )?;
    }
    Ok(())
}

fn usage(
    world: &impl WorldReadOnly,
    policy: &AssetUidPolicyV1,
    day: u64,
) -> Result<AssetUidUsageV1, Error> {
    let Some(bytes) =
        world
            .smart_contract_state()
            .get(&usage_key(&policy.asset_definition_id, &policy.uid, day))
    else {
        return Ok(AssetUidUsageV1 {
            asset_definition_id: policy.asset_definition_id.clone(),
            uid: policy.uid,
            daily_window: policy.daily_window,
            day_start_ms: day,
            spend_amount: Quantity::zero(),
            outgoing_amount: Quantity::zero(),
        });
    };
    let value: AssetUidUsageV1 = decode(bytes)?;
    if value.spend_amount > value.outgoing_amount
        || value.asset_definition_id != policy.asset_definition_id
        || value.uid != policy.uid
        || value.daily_window != policy.daily_window
        || value.day_start_ms != day
    {
        return Err(reject("asset UID activity differs from its canonical key"));
    }
    Ok(value)
}

#[path = "asset_uid_activity.rs"]
mod activity;
pub use activity::MovementActivity;

/// Exact purpose provenance supplied only by the sealed native movement kernel.
pub struct Movement<'a> {
    pub(crate) source: &'a AssetId,
    pub(crate) destination: &'a AssetId,
    pub(crate) amount: &'a Quantity,
    pub(crate) activity: MovementActivity,
}

/// Validate a complete ordered occurrence against one exclusive World view.
///
/// Returning encoded writes lets the caller finish every fallible preflight
/// before writing balances. Every sibling wallet is checked against the same
/// exclusive transaction World; independent legs call this separately.
/// Decoder refusals remain bound to that transaction through the actual movement recheck.
pub fn prepare_movements(
    world: &WorldTransaction<'_, '_>,
    movements: &[Movement<'_>],
    now_ms: u64,
) -> Result<Vec<(StatePath, Vec<u8>)>, Error> {
    check_movements(world, movements, now_ms, None)?
        .as_slice()
        .iter()
        .map(|row| row.encode(world))
        .collect()
}

/// Run the same ordered checks without allocating encoded writes or publication keys.
pub fn precheck_movements(
    transaction: &StateTransaction<'_, '_>,
    movements: &[Movement<'_>],
    now_ms: u64,
) -> Result<(), Error> {
    check_movements(transaction.world(), movements, now_ms, None).map(drop)
}

/// Whether one side of a movement has no identity policy, directly or through
/// retained escrow. If neither side has one, holdings and daily activity have
/// no owner to charge, so no later movement of the same assets can meet or
/// change them while the World keeps the same memberships.
pub(crate) fn is_unrestricted(
    world: &WorldTransaction<'_, '_>,
    id: &AssetId,
) -> Result<bool, Error> {
    let policy = beneficial_policy(world, id, |account| {
        member_policy_with_owner(world, id.definition(), account, world)
    })?;
    Ok(policy.is_none())
}

/// Preflight one transfer immediately after its checked debit and credit on
/// this same World view. The transcript is only used for the holding override.
/// Consumption always reads live balances again through `prepare_movements`.
pub(crate) fn precheck_transfer(
    transaction: &StateTransaction<'_, '_>,
    source: &AssetId,
    destination: &AssetId,
    activity: MovementActivity,
    delta: &TransferDeltaTranscript,
) -> Result<(), Error> {
    debug_assert_eq!(source.account(), &delta.from_account);
    debug_assert_eq!(destination.account(), &delta.to_account);
    debug_assert_eq!(source.definition(), &delta.asset_definition);
    debug_assert_eq!(destination.definition(), &delta.asset_definition);
    let movement = Movement {
        source,
        destination,
        amount: &delta.amount,
        activity,
    };
    check_movements(
        transaction.world(),
        &[movement],
        transaction.block_unix_timestamp_ms(),
        Some(delta),
    )
    .map(drop)
}

fn allocation_error(world: &WorldTransaction<'_, '_>, error: ChargedBufferError) -> Error {
    let refusal = match error {
        ChargedBufferError::Admission(original) => original.into(),
        physical @ ChargedBufferError::Allocator { .. } => {
            iroha_allocation::AllocatorRefusal::try_from(physical)
                .expect("matched physical UID scratch refusal")
                .into()
        }
    };
    world.attempt_error_to_instruction_error(
        crate::execution_attempt::ExecutionAttemptError::Deferred(refusal),
    )
}

// A single movement needs at most two balance slots and one calendar slot.
// Admit both in the same order and for the same lifetime as any batch. Only
// their backing changes. The inline owners never escape the movement check
// and its immediate write encoding. Drop rows before refunding their charge.
enum MovementRows<T, const N: usize> {
    Inline {
        rows: arrayvec::ArrayVec<T, N>,
        _charge: AllocationCharge,
    },
    Batch(ChargedBuffer<T>),
}

impl<T, const N: usize> MovementRows<T, N> {
    fn new(count: usize, pool: &AllocationBudget) -> Result<Self, ChargedBufferError> {
        if count != N {
            return ChargedBuffer::new(count, pool).map(Self::Batch);
        }
        let layout = std::alloc::Layout::new::<[T; N]>();
        let mut reservation = pool.try_reserve(layout)?;
        Ok(Self::Inline {
            rows: arrayvec::ArrayVec::new(),
            _charge: reservation
                .try_split(layout)
                .expect("reserved the exact inline movement layout"),
        })
    }

    fn as_slice(&self) -> &[T] {
        match self {
            Self::Inline { rows, .. } => rows.as_slice(),
            Self::Batch(rows) => rows.as_slice(),
        }
    }

    fn as_mut_slice(&mut self) -> &mut [T] {
        match self {
            Self::Inline { rows, .. } => rows.as_mut_slice(),
            Self::Batch(rows) => rows.as_mut_slice(),
        }
    }

    fn insert_reserved(&mut self, index: usize, value: T) {
        match self {
            Self::Inline { rows, .. } => rows.insert(index, value),
            Self::Batch(rows) => rows.insert_reserved(index, value),
        }
    }

    fn truncate(&mut self, len: usize) {
        match self {
            Self::Inline { rows, .. } => rows.truncate(len),
            Self::Batch(rows) => rows.truncate(len),
        }
    }
}

type Balances<'a> = MovementRows<(&'a AssetId, QuantityAccumulator), 2>;
type Activities = MovementRows<activity::Activity, 1>;

fn current_balance(
    world: &WorldTransaction<'_, '_>,
    balances: &Balances<'_>,
    id: &AssetId,
) -> QuantityAccumulator {
    let entries = balances.as_slice();
    match entries.binary_search_by(|(candidate, _)| (*candidate).cmp(id)) {
        Ok(index) => entries[index].1,
        Err(_) => world
            .assets()
            .get(id)
            .map_or_else(QuantityAccumulator::zero, |value| {
                QuantityAccumulator::from_quantity(value.as_ref())
            }),
    }
}

/// The fixed-width account commitment and definition fit inline in the lookup key.
fn custody_balance(
    world: &WorldTransaction<'_, '_>,
    balances: &Balances<'_>,
    definition: &AssetDefinitionId,
    account: &AccountId,
) -> QuantityAccumulator {
    current_balance(
        world,
        balances,
        &AssetId::new(definition.clone(), account.clone()),
    )
}

fn movement_holdings(
    world: &WorldTransaction<'_, '_>,
    policy: &AllocatedAssetUidPolicyV1,
    balances: &Balances<'_>,
) -> Result<QuantityAccumulator, Error> {
    let mut sum = QuantityAccumulator::zero();
    for id in policy.members() {
        sum.try_add_accumulator(&current_balance(world, balances, id))
            .map_err(|_| MathError::Overflow)?;
        for escrow_id in
            super::range_bounds::index_members(world.asset_escrows_by_seller(), id.account())
        {
            let escrow = world
                .asset_escrows()
                .get(escrow_id)
                .ok_or_else(|| reject("asset UID escrow index is inconsistent"))?;
            if escrow.asset_definition == policy.asset_definition_id
                && !escrow.remaining_amount.is_zero()
            {
                let value = custody_balance(
                    world,
                    balances,
                    &policy.asset_definition_id,
                    &escrow.custody,
                );
                sum.try_add_accumulator(&value)
                    .map_err(|_| MathError::Overflow)?;
            }
        }
    }
    Ok(sum)
}

fn check_movements(
    world: &WorldTransaction<'_, '_>,
    movements: &[Movement<'_>],
    now_ms: u64,
    checked_transfer: Option<&TransferDeltaTranscript>,
) -> Result<Activities, Error> {
    let pool = world.sccp_committee_generations.allocation_budget();
    // At most two touched balances and one calendar row per leg. Keep original
    // identifiers borrowed, and all changes in inline canonical arithmetic.
    let mut balances = Balances::new(movements.len().saturating_mul(2), pool)
        .map_err(|error| allocation_error(world, error))?;
    let mut activities =
        Activities::new(movements.len(), pool).map_err(|error| allocation_error(world, error))?;
    // The just-checked single transfer has no preceding legs. Its initial
    // holdings can be read directly from World. Keep both original scratch
    // charges live across every policy read, including absent bindings.
    let replay = if checked_transfer.is_some() {
        debug_assert_eq!(movements.len(), 1);
        &[][..]
    } else {
        movements
    };
    for movement in replay {
        for id in [movement.source, movement.destination] {
            balances.insert_reserved(
                balances.as_slice().len(),
                (
                    id,
                    world
                        .assets()
                        .get(id)
                        .map_or_else(QuantityAccumulator::zero, |value| {
                            QuantityAccumulator::from_quantity(value.as_ref())
                        }),
                ),
            );
        }
    }
    // One comparison orders both live balances and resolves both ports.
    // Keep the sorted, distinct view for policy and escrow lookups. An
    // alias must credit the slot just debited, even at the numeric limit.
    let single = if let [movement] = replay {
        Some(match movement.source.cmp(movement.destination) {
            std::cmp::Ordering::Less => [0, 1],
            std::cmp::Ordering::Equal => {
                balances.truncate(1);
                [0, 0]
            }
            std::cmp::Ordering::Greater => {
                balances.as_mut_slice().swap(0, 1);
                [1, 0]
            }
        })
    } else {
        balances
            .as_mut_slice()
            .sort_unstable_by(|a, b| a.0.cmp(b.0));
        let mut distinct = 0;
        for i in 0..balances.as_slice().len() {
            let entry = balances.as_slice()[i];
            if distinct == 0 || balances.as_slice()[distinct - 1].0 != entry.0 {
                balances.as_mut_slice()[distinct] = entry;
                distinct += 1;
            }
        }
        balances.truncate(distinct);
        None
    };
    for movement in movements {
        let resolve = |id: &AssetId| {
            beneficial_policy(world, id, |account| {
                member_policy_with_owner(world, id.definition(), account, world)
            })
        };
        let source_policy = resolve(movement.source)?;
        let destination_policy = resolve(movement.destination)?;
        if (source_policy.is_some() || destination_policy.is_some())
            && (movement.source.definition() != movement.destination.definition()
                || movement.source.scope() != &AssetBalanceScope::Global
                || movement.destination.scope() != &AssetBalanceScope::Global)
        {
            return Err(reject(
                "asset UID movement requires one exact Global definition",
            ));
        }
        let ceiling = if let Some(policy) = &destination_policy
            && let Some(limit) = &policy.holding_limit
        {
            let before = movement_holdings(world, policy, &balances)?;
            Some(if before.cmp_quantity(limit.get()).is_gt() {
                before
            } else {
                QuantityAccumulator::from_quantity(limit.get())
            })
        } else {
            None
        };
        if let Some(delta) = checked_transfer {
            // Only a holding cap needs the checked post-state. A self-transfer
            // leaves the credit as its sole final balance. Exact IDs preserve
            // the sorted override view for sibling and escrow lookups.
            if ceiling.is_some() {
                balances.insert_reserved(
                    0,
                    (
                        movement.destination,
                        QuantityAccumulator::from_quantity(&delta.to_balance_after),
                    ),
                );
                let order = movement.source.cmp(movement.destination);
                if !order.is_eq() {
                    balances.insert_reserved(
                        usize::from(order.is_gt()),
                        (
                            movement.source,
                            QuantityAccumulator::from_quantity(&delta.from_balance_after),
                        ),
                    );
                }
            }
        } else {
            // Debit first so a self-transfer credits the same updated balance.
            for (id, debit) in [(movement.source, true), (movement.destination, false)] {
                let index = single.map_or_else(
                    || {
                        balances
                            .as_slice()
                            .binary_search_by(|(candidate, _)| (*candidate).cmp(id))
                            .expect("both movement keys were collected")
                    },
                    |slots| slots[usize::from(!debit)],
                );
                let value = &mut balances.as_mut_slice()[index].1;
                if debit {
                    value
                        .try_sub(movement.amount)
                        .map_err(|_| MathError::NotEnoughQuantity)?;
                } else {
                    value
                        .try_add(movement.amount)
                        .map_err(|_| MathError::Overflow)?;
                }
            }
        }
        if let (Some(policy), Some(ceiling)) = (&destination_policy, ceiling)
            && movement_holdings(world, policy, &balances)?
                .cmp_value(&ceiling)
                .is_gt()
        {
            return Err(Error::AssetTransferAdmission(
                AssetTransferAdmissionError::HoldingLimitExceeded(
                    "identity-wide asset holding increase exceeds its current cap".into(),
                ),
            ));
        }
        activity::charge_activity(world, movement, now_ms, &mut activities)?;
    }
    Ok(activities)
}

#[cfg(test)]
#[test]
fn last_uid_leg_still_checks_ordered_debits_aliases_and_credit_overflow() {
    use crate::smartcontracts::isi::sccp::test_support::{authority, blank_state, header};
    use iroha_data_model::asset::AssetValue;

    let state = blank_state();
    let mut block = state.block(header(2));
    let mut tx = block.transaction();
    let definition = iroha_data_model::sccp::escrow::sccp_taira_xor_asset_definition_id();
    let a = AssetId::of(definition.clone(), authority(1));
    let b = AssetId::of(definition.clone(), authority(2));
    let full = AssetId::of(definition, authority(3));
    let one = Quantity::from(1_u32);
    // One bit belongs to the sign of the canonical mantissa.
    let max = (1..iroha_primitives::numeric::MAX_MANTISSA_BITS).fold(Quantity::zero(), |q, _| {
        q.checked_add(&q).unwrap().checked_add(&one).unwrap()
    });
    tx.world
        .assets
        .insert(a.clone(), AssetValue::new(one.clone()));
    tx.world.assets.insert(full.clone(), AssetValue::new(max));
    let leg = |source, destination| Movement {
        source,
        destination,
        amount: &one,
        activity: MovementActivity::Payment,
    };
    let check = |rows: &[Movement<'_>]| prepare_movements(tx.world(), rows, 1);
    assert!(check(&[leg(&a, &b), leg(&b, &a)]).unwrap().is_empty());
    assert_eq!(
        check(&[leg(&a, &b), leg(&a, &b)]).unwrap_err(),
        Error::from(MathError::NotEnoughQuantity)
    );
    assert_eq!(
        check(&[leg(&a, &full)]).unwrap_err(),
        Error::from(MathError::Overflow)
    );
    assert!(check(&[leg(&full, &full)]).unwrap().is_empty());
    // Compare both key orders and aliases with the ordinary multi-leg
    // simulation. A self-transfer of one at the limit is a neutral prefix.
    for source in [&a, &b, &full] {
        for destination in [&a, &b, &full] {
            let single = check(&[leg(source, destination)]);
            let batch = check(&[leg(&full, &full), leg(source, destination)]);
            assert_eq!(single, batch);
            assert_eq!(
                precheck_movements(&tx, &[leg(source, destination)], 1),
                single.map(drop)
            );
        }
    }
    assert_eq!(tx.world.assets.get(&a).unwrap().as_ref(), &one);
    assert!(tx.world.assets.get(&b).is_none());
}

/// Retain the allowed beneficial holding ceiling before funding new custody.
pub fn opening_holding_ceiling(
    world: &impl WorldReadOnly,
    source: &AssetId,
) -> Result<Option<Quantity>, Error> {
    let Some(policy) = member_policy(world, source.definition(), source.account())? else {
        return Ok(None);
    };
    policy
        .holding_limit
        .as_ref()
        .map(|limit| {
            holdings(world, &policy, &BTreeMap::new()).map(|before| before.max(limit.clone()))
        })
        .transpose()
}

/// Check the newly funded escrow before retaining its payer-owned reserve.
/// This closes compound atomic settlements that both fund custody and credit
/// another wallet of the same UID before the escrow record is installed.
pub fn check_opening(
    world: &impl WorldReadOnly,
    escrow: &iroha_data_model::escrow::AssetEscrowRecord,
    holding_ceiling: Option<&Quantity>,
) -> Result<(), Error> {
    let Some(value) = member_policy(world, &escrow.asset_definition, &escrow.seller)? else {
        return Ok(());
    };
    if let Some(limit) = holding_ceiling {
        let total = holdings(world, &value, &BTreeMap::new())?
            .checked_add(&escrow.amount)
            .map_err(|_| MathError::Overflow)?;
        if total > *limit {
            return Err(Error::AssetTransferAdmission(
                AssetTransferAdmissionError::HoldingLimitExceeded(
                    "conditional escrow reserve exceeds identity-wide holding limit".into(),
                ),
            ));
        }
    }
    Ok(())
}

/// Materialize exact owner-query rows from the captured native state.
pub fn views(
    world: &impl WorldReadOnly,
    definition: &AssetDefinitionId,
    selected_uid: Option<&[u8; 32]>,
    ledger_time_ms: u64,
    as_of_height: u64,
) -> Result<Vec<iroha_data_model::asset::uid::AssetUidPolicyViewV1>, Error> {
    let mut policies = Vec::new();
    if let Some(uid) = selected_uid {
        if let Some(value) = policy(world, definition, uid)? {
            policies.push(value);
        }
    } else {
        let prefix = format!("{POLICY_ROOT}{}/", digest(definition));
        for (key, bytes) in world.smart_contract_state().iter() {
            if key.as_ref().starts_with(&prefix) {
                let value: AssetUidPolicyV1 = decode(bytes)?;
                if &value.asset_definition_id != definition
                    || key != &policy_key(definition, &value.uid)
                {
                    return Err(reject("asset UID query encountered a noncanonical policy"));
                }
                value.validate_shape().map_err(reject)?;
                policies.push(value);
            }
        }
    }
    policies
        .into_iter()
        .map(|policy| {
            let day_start_ms = policy
                .daily_window
                .day_start_ms(ledger_time_ms)
                .map_err(reject)?;
            let beneficial_holdings = holdings(world, &policy, &BTreeMap::new())?;
            let usage = usage(world, &policy, day_start_ms)?;
            Ok(iroha_data_model::asset::uid::AssetUidPolicyViewV1 {
                policy,
                beneficial_holdings,
                wallet_holdings: None,
                day_start_ms,
                daily_spend_usage: usage.spend_amount,
                daily_outgoing_usage: usage.outgoing_amount,
                ledger_time_ms,
                as_of_height,
            })
        })
        .collect()
}

fn in_root(key: &StatePath, root: &str) -> bool {
    key.as_ref() == root.trim_end_matches('/') || key.as_ref().starts_with(root)
}

/// Native policy retains definitions/accounts so delete-and-recreate cannot
/// discard membership or daily usage.
pub fn retained(
    world: &impl WorldReadOnly,
    definition: Option<&AssetDefinitionId>,
    account: Option<&AccountId>,
) -> Result<bool, Error> {
    for (key, bytes) in world.smart_contract_state().iter() {
        if in_root(key, POLICY_ROOT) {
            let value: AssetUidPolicyV1 = decode(bytes)?;
            if definition.is_some_and(|id| id == &value.asset_definition_id)
                || account.is_some_and(|id| value.accounts.contains(id))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Validate additive state after restoring a snapshot, including old snapshots
/// with no UID roots. No defaults rewrite historical records or balances.
pub fn validate_persistence(world: &impl WorldReadOnly) -> Result<(), Error> {
    for (key, bytes) in world.smart_contract_state().iter() {
        if in_root(key, POLICY_ROOT) {
            let value: AssetUidPolicyV1 = decode(bytes)?;
            value.validate_shape().map_err(reject)?;
            if key != &policy_key(&value.asset_definition_id, &value.uid) {
                return Err(reject("noncanonical asset UID policy path"));
            }
            let definition = world.asset_definition(&value.asset_definition_id)?;
            if definition.balance_scope_policy()
                != iroha_data_model::asset::AssetBalancePolicy::Global
            {
                return Err(reject("asset UID policy requires a Global definition"));
            }
            for member in &value.accounts {
                world.account(member)?;
                if binding(world, &value.asset_definition_id, member)?
                    .is_none_or(|b| b.uid != value.uid)
                {
                    return Err(reject(
                        "asset UID policy is missing a reciprocal membership",
                    ));
                }
            }
        } else if in_root(key, BINDING_ROOT) {
            let value: AssetUidBindingV1 = decode(bytes)?;
            if key != &binding_key(&value.asset_definition_id, &value.account_id)
                || member_policy(world, &value.asset_definition_id, &value.account_id)?.is_none()
            {
                return Err(reject("orphan or noncanonical asset UID membership"));
            }
        } else if in_root(key, USAGE_ROOT) {
            let value: AssetUidUsageV1 = decode(bytes)?;
            if value.spend_amount > value.outgoing_amount
                || value
                    .daily_window
                    .day_start_ms(value.day_start_ms)
                    .map_err(reject)?
                    != value.day_start_ms
                || key != &usage_key(&value.asset_definition_id, &value.uid, value.day_start_ms)
                || policy(world, &value.asset_definition_id, &value.uid)?
                    .is_none_or(|policy| policy.daily_window != value.daily_window)
            {
                return Err(reject("orphan or noncanonical asset UID usage"));
            }
        }
    }
    Ok(())
}
