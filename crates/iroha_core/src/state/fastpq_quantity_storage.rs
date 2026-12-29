//! Transaction-local raw quantity write detection around the original MV journal.
//!
//! The value journal keeps up to four existing rows private. Each read
//! sees their current value, including readback by a later fee instruction. Every raw mutable lease,
//! insert and remove latches refusal independently of an enclosing callback.
//! Only the sibling quantity owner can use the separate typed write methods.
//! Structural edits open the ordinary checkpoints. Both forms of private
//! custody roll back on refusal before the parent observes any write.

use std::{borrow::Borrow, ops::RangeBounds};

use mv::{
    Key, Value,
    storage::{StorageReadOnly, ValueTransaction},
};

use iroha_data_model::{
    Identifiable as _,
    account::AccountId,
    asset::{
        AssetDefinition, AssetDefinitionId, AssetId, AssetValue,
        definition::AssetConfidentialPolicy,
    },
    isi::error::MintabilityError,
};
use iroha_model_base::metadata::Metadata;
use iroha_primitives::numeric::Quantity;

use super::fastpq_quantity_write_plan::{QuantityWriteKey, QuantityWritePermit, QuantityWritePlan};

/// A metadata and policy lease with no mutable quantity or identity projection.
///
/// The immutable definition remains inspectable. This type deliberately exposes
/// neither `DerefMut` nor a method returning the underlying mutable definition.
/// Only the original storage owner can construct the lease.
pub struct AssetDefinitionMetadataMut<'a> {
    definition: &'a mut AssetDefinition,
}

impl std::ops::Deref for AssetDefinitionMetadataMut<'_> {
    type Target = AssetDefinition;

    fn deref(&self) -> &Self::Target {
        self.definition
    }
}

impl AssetDefinitionMetadataMut<'_> {
    /// Edit application metadata without exposing quantity or balance-scope fields.
    pub(crate) fn metadata_mut(&mut self) -> &mut Metadata {
        self.definition.metadata_mut()
    }

    /// Consume the existing mintability authorization budget without changing supply.
    ///
    /// # Errors
    /// Refuses when the original definition no longer permits minting.
    pub(crate) fn consume_mintability(&mut self) -> Result<bool, MintabilityError> {
        self.definition.consume_mintability()
    }

    /// Apply the already authorized owner change without changing any balance identity.
    pub(crate) fn set_owned_by(&mut self, owner: AccountId) {
        self.definition.set_owned_by(owner);
    }

    /// Apply an already validated confidential-policy transition without changing supply.
    pub(crate) fn set_confidential_policy(&mut self, policy: AssetConfidentialPolicy) {
        self.definition.set_confidential_policy(policy);
    }
}

impl QuantityStorageTransaction<'_, '_, AssetDefinitionId, AssetDefinition> {
    /// Initialize one genuinely absent definition with zero supply. This closed
    /// port cannot replace a lifecycle, change a quantity, or clear an earlier
    /// raw-write observation; the original registration owner supplies the key.
    pub(super) fn register_empty_definition(
        &mut self,
        key: AssetDefinitionId,
        definition: AssetDefinition,
    ) -> Result<(), iroha_data_model::isi::error::InstructionExecutionError> {
        if definition.id() != &key
            || !definition.total_quantity().is_zero()
            || self.inner.get(&key).is_some()
        {
            self.raw_write = true;
            return Err(
                iroha_data_model::isi::error::InstructionExecutionError::InvariantViolation(
                    "asset-definition registration must initialize its exact absent zero supply"
                        .into(),
                ),
            );
        }
        self.inner.insert(key, definition);
        Ok(())
    }

    /// Lease only mutation methods whose implementations cannot write total quantity.
    pub(super) fn metadata_mut(
        &mut self,
        key: &AssetDefinitionId,
    ) -> Option<AssetDefinitionMetadataMut<'_>> {
        self.inner
            .get_mut(key)
            .map(|definition| AssetDefinitionMetadataMut { definition })
    }

    /// Remove the actual definition under its one-shot lifecycle permit. A mismatched
    /// permit preserves business behavior while permanently refusing candidate capture.
    pub(super) fn retire_definition(
        &mut self,
        key: &AssetDefinitionId,
        incarnation: Option<iroha_data_model::nexus::AxtAssetIncarnationV1>,
        plan: &mut QuantityWritePlan<QuantityWriteKey, Quantity>,
    ) -> Option<AssetDefinition> {
        let permit = plan.consume_retirement(
            key,
            incarnation,
            self.inner.get(key).map(AssetDefinition::total_quantity),
        );
        if permit.is_err() {
            self.raw_write = true;
        }
        let previous = self.inner.remove(key.clone());
        if let Ok(permit) = permit {
            permit.applied();
        }
        previous
    }

    /// Perform one original supply write; failed capture cannot alter business state.
    /// A mismatch remains sticky in both the plan and the raw-write observation.
    pub(super) fn write_supply(
        &mut self,
        key: &AssetDefinitionId,
        after: Quantity,
        plan: &mut QuantityWritePlan<QuantityWriteKey, Quantity>,
    ) -> bool {
        let Some(definition) = self.inner.get_mut(key) else {
            return false;
        };
        let permit = plan.consume_supply(key, definition.total_quantity(), &after);
        if permit.is_err() {
            self.raw_write = true;
        }
        definition.total_quantity = after;
        if let Ok(permit) = permit {
            permit.applied();
        }
        true
    }
}

impl QuantityStorageTransaction<'_, '_, AssetId, AssetValue> {
    /// Use a single live lookup for both physical presence and the exact write
    /// permit. On absence the caller must first emit creation and index the
    /// holder. No touch, permit consumption or raw-write observation occurs then.
    pub(super) fn replace_present_balance(
        &mut self,
        key: &AssetId,
        after: AssetValue,
        plan: Option<&mut QuantityWritePlan<QuantityWriteKey, Quantity>>,
    ) -> Result<(), AssetValue> {
        let permit = self
            .inner
            .replace_present_with(key, after, |before, after| {
                let permit = plan.and_then(|plan| {
                    plan.consume_balance(key, before.as_ref(), after.as_ref())
                        .ok()
                });
                if permit.is_none() {
                    self.raw_write = true;
                }
                permit
            })?;
        if let Some(permit) = permit {
            permit.applied();
        }
        Ok(())
    }

    /// Replace or remove one original balance under one exact ordered projection permit.
    /// A missing balance has quantity zero; physical absence remains owned by World.
    pub(super) fn write_balance(
        &mut self,
        key: AssetId,
        after: Option<AssetValue>,
        plan: &mut QuantityWritePlan<QuantityWriteKey, Quantity>,
    ) -> Option<AssetValue> {
        let zero = Quantity::zero();
        let before_quantity = self.inner.get(&key).map_or(&zero, AsRef::as_ref);
        let after_quantity = after.as_ref().map_or(&zero, AsRef::as_ref);
        let permit = plan.consume_balance(&key, before_quantity, after_quantity);
        self.apply_balance(key, after, permit.ok())
    }

    // Both an absent plan and a refused permit latch a raw mutation. Keep
    // the exact permit live until the original private MV operation returns.
    fn apply_balance(
        &mut self,
        key: AssetId,
        after: Option<AssetValue>,
        permit: Option<QuantityWritePermit<'_, QuantityWriteKey, Quantity>>,
    ) -> Option<AssetValue> {
        if permit.is_none() {
            self.raw_write = true;
        }
        let previous = match after {
            Some(value) => self.inner.insert(key, value),
            None => self.inner.remove(key),
        };
        if let Some(permit) = permit {
            permit.applied();
        }
        previous
    }
}

/// The original quantity storage transaction and a sticky raw-write observation.
pub struct QuantityStorageTransaction<'block, 'store, K: Key, V: Value> {
    inner: ValueTransaction<'block, 'store, K, V>,
    raw_write: bool,
}

impl<'block, 'store, K: Key, V: Value> QuantityStorageTransaction<'block, 'store, K, V> {
    /// Retain the exact MV rollback owner without reconstructing its contents.
    pub(super) fn new(inner: ValueTransaction<'block, 'store, K, V>) -> Self {
        Self {
            inner,
            raw_write: false,
        }
    }

    /// Whether any untyped mutation or mutable lease escaped the write ports.
    pub(super) const fn has_raw_write(&self) -> bool {
        self.raw_write
    }

    /// A raw mutable lease cannot inherit an enclosing quantity callback's authority.
    pub(crate) fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        if self.inner.get(key).is_some() {
            self.raw_write = true;
        }
        self.inner.get_mut(key)
    }

    /// Raw replacement remains valid business execution but refuses quantity export.
    pub(crate) fn insert(&mut self, key: K, value: V) -> Option<V> {
        self.raw_write = true;
        self.inner.insert(key, value)
    }

    /// Even an absent raw removal remains an explicit untyped write attempt.
    pub(crate) fn remove(&mut self, key: K) -> Option<V> {
        self.raw_write = true;
        self.inner.remove(key)
    }

    /// Apply exactly the original MV transaction after the outer owner observes refusal.
    pub(super) fn apply(self) {
        self.inner.apply();
    }

    // A callback flag, restored final balance or caller-supplied key must never
    // reset `raw_write` or turn an untyped lease into an owned mutation.
}

// Read-only dereferencing preserves original view/preimage/touched-key access.
// There is intentionally no DerefMut and no mutable-inner/into-inner accessor.
impl<'block, 'store, K: Key, V: Value> std::ops::Deref
    for QuantityStorageTransaction<'block, 'store, K, V>
{
    type Target = ValueTransaction<'block, 'store, K, V>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

impl<K: Key, V: Value> StorageReadOnly<K, V> for QuantityStorageTransaction<'_, '_, K, V> {
    type Iter<'a>
        = <ValueTransaction<'a, 'a, K, V> as StorageReadOnly<K, V>>::Iter<'a>
    where
        Self: 'a;
    type RangeIter<'a>
        = <ValueTransaction<'a, 'a, K, V> as StorageReadOnly<K, V>>::RangeIter<'a>
    where
        Self: 'a;

    fn get<Q>(&self, key: &Q) -> Option<&V>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.inner.get(key)
    }
    fn iter(&self) -> Self::Iter<'_> {
        self.inner.iter()
    }
    fn range<Q>(&self, bounds: impl RangeBounds<Q>) -> Self::RangeIter<'_>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        self.inner.range(bounds)
    }
    fn first_key_value(&self) -> Option<(&K, &V)> {
        self.inner.first_key_value()
    }
    fn last_key_value(&self) -> Option<(&K, &V)> {
        self.inner.last_key_value()
    }
    fn len(&self) -> usize {
        self.inner.len()
    }
}

#[cfg(test)]
mod tests {
    use super::super::fastpq_quantity_write_plan::{ExpectedQuantityWrite, QuantityWritePlanError};
    use super::*;
    use iroha_data_model::{
        Registrable,
        asset::{AssetBalancePolicy, Mintable},
    };
    use iroha_model_base::domain::DomainId;
    use iroha_primitives::{json::Json, numeric::Quantity};
    use iroha_test_samples::{ALICE_ID, BOB_ID};
    use mv::storage::Storage;

    fn definition() -> (AssetDefinitionId, AssetDefinition) {
        let id = AssetDefinitionId::derive_from_components(
            DomainId::try_new("quantity-write-owner", "universal").unwrap(),
            "units".parse().unwrap(),
        );
        let mut definition =
            AssetDefinition::numeric(id.clone(), "Units", AssetBalancePolicy::Global, None)
                .build(&ALICE_ID);
        definition.total_quantity = Quantity::from(17_u32);
        (id, definition)
    }

    fn expected(
        key: QuantityWriteKey,
        before: u32,
        after: u32,
    ) -> ExpectedQuantityWrite<QuantityWriteKey, Quantity> {
        ExpectedQuantityWrite {
            key,
            before: Quantity::from(before),
            after: Quantity::from(after),
        }
    }

    #[test]
    fn registration_initializes_only_original_absent_zero_supply_and_rolls_back() {
        let (id, mut definition) = definition();
        definition.total_quantity = Quantity::zero();
        let storage = Storage::<AssetDefinitionId, AssetDefinition>::default();
        let mut block = storage.block();
        {
            let mut transaction = QuantityStorageTransaction::new(block.value_transaction());
            transaction
                .register_empty_definition(id.clone(), definition.clone())
                .unwrap();
            assert!(!transaction.has_raw_write());
            assert_eq!(transaction.get(&id), Some(&definition));
        }
        assert!(
            block.get(&id).is_none(),
            "the original transaction owns rollback"
        );
        let mut transaction = QuantityStorageTransaction::new(block.value_transaction());
        transaction
            .register_empty_definition(id.clone(), definition.clone())
            .unwrap();
        transaction.apply();
        assert_eq!(block.get(&id), Some(&definition));
    }

    #[test]
    fn registration_refuses_foreign_nonzero_and_existing_supply_without_replacement() {
        for mutation in 0..3 {
            let (id, mut definition) = definition();
            let mut storage = Storage::<AssetDefinitionId, AssetDefinition>::default();
            let original = definition.clone();
            if mutation == 2 {
                storage.insert(id.clone(), original.clone());
            }
            let mut block = storage.block();
            let mut transaction = QuantityStorageTransaction::new(block.value_transaction());
            if mutation != 1 {
                definition.total_quantity = Quantity::zero();
            }
            let key = if mutation == 0 {
                AssetDefinitionId::derive_from_components(
                    DomainId::try_new("foreign-registration", "universal").unwrap(),
                    "units".parse().unwrap(),
                )
            } else {
                id.clone()
            };
            assert!(
                transaction
                    .register_empty_definition(key.clone(), definition)
                    .is_err()
            );
            assert!(transaction.has_raw_write());
            assert_eq!(transaction.get(&id), (mutation == 2).then_some(&original));
            if mutation == 0 {
                assert!(transaction.get(&key).is_none());
            }
        }
    }

    #[test]
    fn authorized_zero_registration_cannot_clear_a_prior_raw_write() {
        let (id, mut definition) = definition();
        definition.total_quantity = Quantity::zero();
        let storage = Storage::<AssetDefinitionId, AssetDefinition>::default();
        let mut block = storage.block();
        let mut transaction = QuantityStorageTransaction::new(block.value_transaction());
        assert!(transaction.remove(id.clone()).is_none());
        assert!(transaction.has_raw_write());
        transaction
            .register_empty_definition(id.clone(), definition.clone())
            .unwrap();
        assert!(transaction.has_raw_write());
        assert_eq!(transaction.get(&id), Some(&definition));
    }

    #[test]
    fn ordered_permits_survive_repeated_debits_and_a_separate_fee_recipient() {
        let (id, _) = definition();
        let fee = AssetDefinitionId::derive_from_components(
            DomainId::try_new("quantity-write-owner", "universal").unwrap(),
            "fee".parse().unwrap(),
        );
        let keys = [
            AssetId::of(id.clone(), ALICE_ID.clone()),
            AssetId::of(id, BOB_ID.clone()),
            AssetId::of(fee.clone(), ALICE_ID.clone()),
            AssetId::of(fee, BOB_ID.clone()),
        ];
        for count in [3, 4] {
            for apply in [false, true] {
                let value = |n: u32| AssetValue::new(Quantity::from(n));
                let storage = Storage::from_iter(keys.iter().cloned().map(|k| (k, value(10))));
                let mut block = storage.block();
                let mut tx = QuantityStorageTransaction::new(block.value_transaction());
                let edits = [(0, 10, 9), (1, 10, 11), (2, 10, 8), (0, 9, 7), (3, 10, 12)];
                let ordered = &edits[..=count];
                let mut plan = QuantityWritePlan::new(
                    ordered
                        .iter()
                        .map(|&(i, before, after)| {
                            expected(QuantityWriteKey::Balance(keys[i].clone()), before, after)
                        })
                        .collect(),
                    ordered.len(),
                )
                .unwrap();
                for &(i, before, after) in ordered {
                    assert_eq!(tx.get(&keys[i]), Some(&value(before)));
                    tx.replace_present_balance(&keys[i], value(after), Some(&mut plan))
                        .unwrap();
                    assert_eq!(tx.get_before_transaction(&keys[i]), Some(&value(10)));
                }
                assert_eq!(tx.touched_entries().count(), count);
                plan.finish().unwrap();
                assert!(!tx.has_raw_write());
                if apply {
                    tx.apply();
                } else {
                    drop(tx);
                }
                for (i, after) in [7, 11, 8, 12].into_iter().enumerate() {
                    let expected = if apply && i < count { after } else { 10 };
                    assert_eq!(block.get(&keys[i]), Some(&value(expected)));
                    assert_eq!(block.get_before_block(&keys[i]), Some(&value(10)));
                }
            }
        }
    }

    #[test]
    fn original_balance_and_supply_stores_consume_one_ordered_repeated_key_plan() {
        let (id, definition) = definition();
        let alice = AssetId::of(id.clone(), ALICE_ID.clone());
        let bob = AssetId::of(id.clone(), BOB_ID.clone());
        let mut definitions = Storage::<AssetDefinitionId, AssetDefinition>::default();
        definitions.insert(id.clone(), definition);
        let mut balances = Storage::<AssetId, AssetValue>::default();
        balances.insert(alice.clone(), AssetValue::new(Quantity::from(10_u32)));
        let mut definition_block = definitions.block();
        let mut balance_block = balances.block();
        let mut definitions = QuantityStorageTransaction::new(definition_block.value_transaction());
        let mut balances = QuantityStorageTransaction::new(balance_block.value_transaction());
        let mut plan = QuantityWritePlan::new(
            vec![
                expected(QuantityWriteKey::Balance(alice.clone()), 10, 9),
                expected(QuantityWriteKey::Balance(bob.clone()), 0, 1),
                expected(QuantityWriteKey::Balance(alice.clone()), 9, 14),
                expected(QuantityWriteKey::Supply(id.clone()), 17, 22),
            ],
            4,
        )
        .unwrap();
        balances.write_balance(
            alice.clone(),
            Some(AssetValue::new(Quantity::from(9_u32))),
            &mut plan,
        );
        balances.write_balance(
            bob.clone(),
            Some(AssetValue::new(Quantity::from(1_u32))),
            &mut plan,
        );
        balances.write_balance(
            alice.clone(),
            Some(AssetValue::new(Quantity::from(14_u32))),
            &mut plan,
        );
        assert!(definitions.write_supply(&id, Quantity::from(22_u32), &mut plan));
        assert!(matches!(plan.finish(), Ok(())));
        assert!(!balances.has_raw_write());
        assert!(!definitions.has_raw_write());
        assert_eq!(
            balances.get(&alice).unwrap().as_ref(),
            &Quantity::from(14_u32)
        );
        assert_eq!(balances.get(&bob).unwrap().as_ref(), &Quantity::from(1_u32));
        assert_eq!(
            definitions.get(&id).unwrap().total_quantity(),
            &Quantity::from(22_u32)
        );
    }

    #[test]
    fn present_balance_reuses_only_the_current_private_preimage() {
        let (id, _) = definition();
        let payer = AssetId::of(id.clone(), ALICE_ID.clone());
        let absent = AssetId::of(id, BOB_ID.clone());
        let value = |amount: u32| AssetValue::new(Quantity::from(amount));
        let mut store = Storage::<AssetId, AssetValue>::default();
        store.insert(payer.clone(), value(10));
        let mut block = store.block();
        let mut plan = QuantityWritePlan::new(
            vec![
                expected(QuantityWriteKey::Balance(payer.clone()), 10, 0),
                expected(QuantityWriteKey::Balance(payer.clone()), 0, 4),
                expected(QuantityWriteKey::Balance(payer.clone()), 10, 3),
            ],
            3,
        )
        .unwrap();
        let mut child = QuantityStorageTransaction::new(block.value_transaction());
        assert_eq!(
            child.replace_present_balance(&absent, value(9), Some(&mut plan)),
            Err(value(9))
        );
        assert!(child.get(&absent).is_none());
        for amount in [0, 4] {
            child
                .replace_present_balance(&payer, value(amount), Some(&mut plan))
                .unwrap();
            assert!(!child.has_raw_write());
        }
        child
            .replace_present_balance(&payer, value(3), Some(&mut plan))
            .unwrap();
        assert!(plan.finish().is_err());
        assert!(child.has_raw_write());
        assert_eq!(child.get(&payer), Some(&value(3)));
        drop(child);
        assert_eq!(block.get(&payer), Some(&value(10)));
        let mut raw = QuantityStorageTransaction::new(block.value_transaction());
        raw.replace_present_balance(&payer, value(0), None).unwrap();
        assert!(raw.has_raw_write());
        raw.apply();
        assert_eq!(block.get(&payer), Some(&value(0)));
    }

    #[test]
    fn rejected_projection_preserves_business_write_and_latches_original_owner_failure() {
        let (id, definition) = definition();
        let alice = AssetId::of(id.clone(), ALICE_ID.clone());
        let mut balances = Storage::<AssetId, AssetValue>::default();
        balances.insert(alice.clone(), AssetValue::new(Quantity::from(10_u32)));
        let mut balance_block = balances.block();
        let mut balances = QuantityStorageTransaction::new(balance_block.value_transaction());
        let mut plan = QuantityWritePlan::new(
            vec![expected(QuantityWriteKey::Balance(alice.clone()), 10, 9)],
            1,
        )
        .unwrap();
        balances.write_balance(
            alice.clone(),
            Some(AssetValue::new(Quantity::from(8_u32))),
            &mut plan,
        );
        assert_eq!(
            balances.get(&alice).unwrap().as_ref(),
            &Quantity::from(8_u32)
        );
        assert!(balances.has_raw_write());
        assert!(matches!(
            plan.finish(),
            Err(QuantityWritePlanError::Mismatch)
        ));
        let mut definitions = Storage::<AssetDefinitionId, AssetDefinition>::default();
        definitions.insert(id.clone(), definition);
        let mut definition_block = definitions.block();
        let mut definitions = QuantityStorageTransaction::new(definition_block.value_transaction());
        let mut plan = QuantityWritePlan::new(
            vec![expected(QuantityWriteKey::Supply(id.clone()), 17, 22)],
            1,
        )
        .unwrap();
        assert!(definitions.write_supply(&id, Quantity::from(23_u32), &mut plan));
        assert_eq!(
            definitions.get(&id).unwrap().total_quantity(),
            &Quantity::from(23_u32)
        );
        assert!(definitions.has_raw_write());
        assert!(matches!(
            plan.finish(),
            Err(QuantityWritePlanError::Mismatch)
        ));
    }

    #[test]
    fn valid_callback_permits_cannot_clear_an_intervening_restored_raw_write() {
        let (id, _) = definition();
        let alice = AssetId::of(id, ALICE_ID.clone());
        let mut storage = Storage::<AssetId, AssetValue>::default();
        storage.insert(alice.clone(), AssetValue::new(Quantity::from(10_u32)));
        let mut block = storage.block();
        let mut transaction = QuantityStorageTransaction::new(block.value_transaction());
        let mut plan = QuantityWritePlan::new(
            vec![
                expected(QuantityWriteKey::Balance(alice.clone()), 10, 9),
                expected(QuantityWriteKey::Balance(alice.clone()), 9, 14),
            ],
            2,
        )
        .unwrap();
        let callback =
            |transaction: &mut QuantityStorageTransaction<'_, '_, AssetId, AssetValue>,
             plan: &mut QuantityWritePlan<QuantityWriteKey, Quantity>| {
                transaction.write_balance(
                    alice.clone(),
                    Some(AssetValue::new(Quantity::from(9_u32))),
                    plan,
                );
                let raw = transaction.get_mut(&alice).unwrap();
                **raw = Quantity::from(99_u32);
                **raw = Quantity::from(9_u32);
                transaction.write_balance(
                    alice.clone(),
                    Some(AssetValue::new(Quantity::from(14_u32))),
                    plan,
                );
            };
        callback(&mut transaction, &mut plan);
        assert!(matches!(plan.finish(), Ok(())));
        assert!(
            transaction.has_raw_write(),
            "a completed port plan cannot clear the independent storage refusal"
        );
        drop(transaction);
        assert_eq!(block.get(&alice).unwrap().as_ref(), &Quantity::from(10_u32));
    }

    #[test]
    fn metadata_lease_preserves_quantity_and_exact_identity_through_every_allowed_method() {
        let (id, mut original) = definition();
        original.set_mintable(Mintable::Once);
        let spec = original.spec();
        let mut storage = Storage::<AssetDefinitionId, AssetDefinition>::default();
        storage.insert(id.clone(), original);
        let mut block = storage.block();
        let mut transaction = QuantityStorageTransaction::new(block.value_transaction());
        {
            let mut metadata = transaction.metadata_mut(&id).unwrap();
            metadata
                .metadata_mut()
                .insert("key".parse().unwrap(), Json::new("value"));
            assert!(metadata.consume_mintability().unwrap());
            assert!(metadata.consume_mintability().is_err());
            metadata.set_owned_by(BOB_ID.clone());
            metadata.set_confidential_policy(AssetConfidentialPolicy::convertible());
            assert_eq!(metadata.total_quantity(), &Quantity::from(17_u32));
            assert_eq!(metadata.spec(), spec);
            assert_eq!(metadata.id, id);
            assert_eq!(metadata.balance_scope_policy(), AssetBalancePolicy::Global);
            assert_eq!(metadata.owned_by(), &*BOB_ID);
            assert_eq!(metadata.mintable(), Mintable::Not);
        }
        assert!(!transaction.has_raw_write());
        transaction.apply();
        let applied = block.get(&id).unwrap();
        assert_eq!(applied.total_quantity(), &Quantity::from(17_u32));
        assert_eq!(applied.owned_by(), &*BOB_ID);
    }

    #[test]
    fn raw_supply_lease_stays_refused_after_restoration_and_metadata_access() {
        let (id, original) = definition();
        let mut storage = Storage::<AssetDefinitionId, AssetDefinition>::default();
        storage.insert(id.clone(), original);
        let mut block = storage.block();
        let mut transaction = QuantityStorageTransaction::new(block.value_transaction());
        {
            let definition = transaction.get_mut(&id).unwrap();
            definition.total_quantity = Quantity::from(99_u32);
            definition.total_quantity = Quantity::from(17_u32);
        }
        assert!(transaction.has_raw_write());
        transaction
            .metadata_mut(&id)
            .unwrap()
            .set_owned_by(BOB_ID.clone());
        assert!(transaction.has_raw_write());
        assert_eq!(
            transaction.get(&id).unwrap().total_quantity(),
            &Quantity::from(17_u32)
        );
        drop(transaction);
        assert_eq!(block.get(&id).unwrap().owned_by(), &*ALICE_ID);
        assert_eq!(
            block.get(&id).unwrap().total_quantity(),
            &Quantity::from(17_u32)
        );
    }

    #[test]
    fn reads_preserve_original_transaction_and_do_not_claim_mutation() {
        let mut storage = Storage::<u64, u64>::default();
        storage.insert(1, 10);
        let mut block = storage.block();
        let transaction = QuantityStorageTransaction::new(block.value_transaction());
        assert!(!transaction.has_raw_write());
        assert_eq!(transaction.get(&1), Some(&10));
        assert_eq!(transaction.get_before_transaction(&1), Some(&10));
        assert_eq!(transaction.iter().collect::<Vec<_>>(), vec![(&1, &10)]);
        assert_eq!(
            transaction.range(1..=1).collect::<Vec<_>>(),
            vec![(&1, &10)]
        );
        assert_eq!(transaction.first_key_value(), Some((&1, &10)));
        assert_eq!(transaction.last_key_value(), Some((&1, &10)));
        assert_eq!(transaction.len(), 1);
        assert!(!transaction.has_raw_write());
    }

    #[test]
    fn raw_lease_is_sticky_even_when_restored_before_return() {
        let mut storage = Storage::<u64, u64>::default();
        storage.insert(1, 10);
        let mut block = storage.block();
        let mut transaction = QuantityStorageTransaction::new(block.value_transaction());
        assert!(transaction.get_mut(&99).is_none());
        assert!(!transaction.has_raw_write());
        let value = transaction.get_mut(&1).unwrap();
        *value = 20;
        *value = 10;
        assert!(transaction.has_raw_write());
        assert_eq!(transaction.get(&1), Some(&10));
        assert_eq!(transaction.touched_entries().count(), 1);
    }

    #[test]
    fn insert_and_remove_cannot_launder_each_other_or_the_original_value() {
        let mut storage = Storage::<u64, u64>::default();
        storage.insert(1, 10);
        let mut block = storage.block();
        let mut transaction = QuantityStorageTransaction::new(block.value_transaction());
        assert_eq!(transaction.insert(1, 10), Some(10));
        assert!(transaction.has_raw_write());
        assert_eq!(transaction.insert(2, 20), None);
        assert_eq!(transaction.remove(2), Some(20));
        assert_eq!(transaction.remove(99), None);
        assert!(transaction.has_raw_write());
        assert_eq!(transaction.get(&1), Some(&10));
        assert_eq!(transaction.get(&2), None);
    }

    #[test]
    fn refusal_and_mutations_share_original_rollback_but_apply_preserves_business_state() {
        let mut storage = Storage::<u64, u64>::default();
        storage.insert(1, 10);
        let mut block = storage.block();
        {
            let mut transaction = QuantityStorageTransaction::new(block.value_transaction());
            transaction.insert(1, 20);
            assert!(transaction.has_raw_write());
        }
        assert_eq!(block.get(&1), Some(&10));
        let mut transaction = QuantityStorageTransaction::new(block.value_transaction());
        assert!(!transaction.has_raw_write());
        transaction.insert(1, 30);
        assert!(transaction.has_raw_write());
        transaction.apply();
        assert_eq!(block.get(&1), Some(&30));
    }
}
