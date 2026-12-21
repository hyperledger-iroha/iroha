//! Historical liability for retained stake in the root carrier's height domain.

use super::{BTreeMap, PublicLaneStakeShare, PublicLaneUnbonding, Quantity};
use iroha_primitives::numeric::{QuantityAccumulator, XOR_QUANTITY_SCALE};

type Lots = BTreeMap<u64, Quantity>;

fn reconcile(lots: &Lots, expected: &Quantity) -> Result<(), &'static str> {
    if lots.len() > PublicLaneStakeShare::MAX_LOTS {
        return Err("stake exceeds maximum historical lot capacity");
    }
    let mut sum = QuantityAccumulator::zero();
    for (&start, amount) in lots {
        if start == 0 || amount.is_zero() || amount.scale() > XOR_QUANTITY_SCALE {
            return Err("invalid stake lot height or XOR amount");
        }
        sum.try_add(amount).map_err(|_| "stake lot sum overflow")?;
    }
    if !sum.cmp_quantity(expected).is_eq() {
        return Err("historical stake lots do not match principal");
    }
    Ok(())
}

impl PublicLaneStakeShare {
    /// Maximum distinct liability starts per bonded position or pending request.
    pub const MAX_LOTS: usize = 64;

    /// Check every retained lot against its principal without allocating.
    ///
    /// # Errors
    /// Rejects malformed, excessive or unreconciled lots.
    pub fn validate_lots(&self) -> Result<(), &'static str> {
        reconcile(&self.lots, &self.bonded)?;
        for request in self.pending_unbonds.values() {
            request.validate_lots()?;
        }
        Ok(())
    }

    /// Combine old starts at the last such start. The caller must first establish that
    /// no native, lane or SCCP liability can distinguish the merged heights.
    ///
    /// # Errors
    /// Refuses inconsistent or unrepresentable principal without changing the share.
    pub fn coalesce_bonded_lots(
        &mut self,
        starts: std::ops::RangeInclusive<u64>,
    ) -> Result<(), &'static str> {
        reconcile(&self.lots, &self.bonded)?;
        if starts.is_empty() {
            return Ok(());
        }
        let mut range = self.lots.range(starts.clone());
        let Some((&last, _)) = range.next_back() else {
            return Ok(());
        };
        if range.next().is_none() {
            return Ok(());
        }
        let amount =
            self.lots
                .range(starts.clone())
                .try_fold(Quantity::zero(), |sum, (_, value)| {
                    sum.checked_add(value)
                        .map_err(|_| "stake lot subtotal overflow")
                })?;
        self.lots.retain(|start, _| !starts.contains(start));
        self.lots.insert(last, amount);
        Ok(())
    }

    /// Record a top-up before the caller increases the bonded total.
    ///
    /// # Errors
    /// Refuses a malformed deposit, exhausted lot capacity or arithmetic overflow.
    pub fn add_bonded_lot(&mut self, start: u64, amount: &Quantity) -> Result<(), &'static str> {
        reconcile(&self.lots, &self.bonded)?;
        if start == 0 || amount.is_zero() || amount.scale() > XOR_QUANTITY_SCALE {
            return Err("invalid stake lot height or XOR amount");
        }
        if let Some(previous) = self.lots.get_mut(&start) {
            *previous = previous
                .checked_add(amount)
                .map_err(|_| "stake lot overflow")?;
        } else {
            if self.lots.len() >= Self::MAX_LOTS {
                return Err("stake exceeds maximum historical lot capacity");
            }
            self.lots.insert(start, amount.clone());
        }
        Ok(())
    }

    /// Move the oldest starts into one withdrawal before decreasing the bonded total.
    /// This preserves each unit's liability even if the request spans several top-ups.
    ///
    /// # Errors
    /// Refuses malformed or insufficient principal without changing the lots.
    pub fn take_bonded_lots(
        &mut self,
        amount: &Quantity,
    ) -> Result<BTreeMap<u64, Quantity>, &'static str> {
        reconcile(&self.lots, &self.bonded)?;
        if amount.is_zero() || amount > &self.bonded || amount.scale() > XOR_QUANTITY_SCALE {
            return Err("invalid amount of stake lots requested");
        }
        if amount == &self.bonded {
            // Even a reconciled total can have an unrepresentable intermediate
            // remainder. Preserve oldest-first arithmetic before moving the map.
            let mut remaining = QuantityAccumulator::from_quantity(amount);
            for lot in self.lots.values() {
                remaining.try_sub(lot).map_err(|_| "stake lot underflow")?;
            }
            return Ok(std::mem::take(&mut self.lots));
        }
        let mut taken = Lots::new();
        let mut remaining = amount.clone();
        let mut residual = None;
        for (&start, lot) in &self.lots {
            let part = lot.min(&remaining);
            taken.insert(start, part.clone());
            if part < lot {
                residual = Some((
                    start,
                    lot.checked_sub(part).map_err(|_| "stake lot underflow")?,
                ));
            }
            remaining = remaining
                .checked_sub(part)
                .map_err(|_| "stake lot underflow")?;
            if remaining.is_zero() {
                break;
            }
        }
        for start in taken.keys() {
            self.lots.remove(start);
        }
        if let Some((start, amount)) = residual {
            self.lots.insert(start, amount);
        }
        Ok(taken)
    }
}

impl PublicLaneUnbonding {
    /// Check that the withdrawal contains exactly the principal from its original lots.
    ///
    /// # Errors
    /// Rejects malformed, excessive or unreconciled lots and empty requests.
    pub fn validate_lots(&self) -> Result<(), &'static str> {
        if self.amount.is_zero() {
            return Err("empty stake withdrawal");
        }
        reconcile(&self.lots, &self.amount)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::AccountId;
    use iroha_crypto::{Algorithm, Hash, KeyPair};
    use iroha_model_base::topology::LaneId;
    use norito::codec::{Decode, Encode};

    fn share() -> PublicLaneStakeShare {
        let owner = AccountId::new(
            KeyPair::try_from_seed(vec![3; 32], Algorithm::Ed25519)
                .unwrap()
                .public_key()
                .clone(),
        );
        PublicLaneStakeShare {
            lane_id: LaneId::SINGLE,
            staker: owner.clone(),
            validator: owner,
            bonded: Quantity::zero(),
            lots: Lots::new(),
            pending_unbonds: BTreeMap::new(),
            metadata: Default::default(),
        }
    }

    #[test]
    fn full_withdrawal_moves_the_original_lots_and_preserves_intermediate_checks() {
        let mut position = share();
        let half = "0.5".parse::<Quantity>().unwrap();
        position.lots = Lots::from([(1, half.clone()), (4, half.clone()), (8, 9_u64.into())]);
        position.bonded = 10_u64.into();
        let original = position.lots.clone();
        let first = std::ptr::from_ref(&position.lots[&1]);
        let taken = position.take_bonded_lots(&10_u64.into()).unwrap();
        assert!(position.lots.is_empty());
        assert_eq!(taken, original);
        assert!(std::ptr::eq(first, &taken[&1]));

        // 10^153 fits the V1 signed mantissa, but 10^153 - 0.5 does not.
        let total = format!("1{}", "0".repeat(153)).parse::<Quantity>().unwrap();
        let last = total.checked_sub(&Quantity::one()).unwrap();
        position.lots = Lots::from([(1, half.clone()), (4, half.clone()), (8, last)]);
        position.bonded = total.clone();
        position.validate_lots().unwrap();
        assert!(total.checked_sub(&half).is_err());
        let before = position.clone();
        assert_eq!(
            position.take_bonded_lots(&total),
            Err("stake lot underflow")
        );
        assert_eq!(position, before);
    }

    #[test]
    fn withdrawal_preserves_exact_lots_across_wire_and_rejects_substitution() {
        let mut position = share();
        for start in [1, 1, 6, 10] {
            position.add_bonded_lot(start, &Quantity::one()).unwrap();
            position.bonded = position.bonded.checked_add(&Quantity::one()).unwrap();
        }
        let amount = "2.25".parse::<Quantity>().unwrap();
        let lots = position.take_bonded_lots(&amount).unwrap();
        position.bonded = position.bonded.checked_sub(&amount).unwrap();
        assert_eq!(
            lots,
            Lots::from([(1, 2u64.into()), (6, "0.25".parse().unwrap())])
        );
        assert_eq!(
            position.lots,
            Lots::from([(6, "0.75".parse().unwrap()), (10, 1u64.into())])
        );
        let request_id = Hash::new(b"historical-lots");
        position.pending_unbonds.insert(
            request_id,
            PublicLaneUnbonding {
                request_id,
                amount,
                lots,
                release_at_ms: 100,
                slashable_through_height: 12,
                liability_release_height: 18,
            },
        );
        position.validate_lots().unwrap();
        assert_eq!(
            PublicLaneStakeShare::decode(&mut position.encode().as_slice()).unwrap(),
            position
        );
        let original =
            super::super::public_lane_unbonding_commitment(&position.pending_unbonds[&request_id])
                .unwrap();
        let request = position.pending_unbonds.get_mut(&request_id).unwrap();
        let value = request.lots.remove(&6).unwrap();
        request.lots.insert(7, value);
        assert_ne!(
            original,
            super::super::public_lane_unbonding_commitment(request).unwrap()
        );
        request.lots.clear();
        assert!(position.validate_lots().is_err());
    }

    #[test]
    fn only_expired_starts_can_make_room_at_capacity() {
        let mut position = share();
        for height in 1..=u64::try_from(PublicLaneStakeShare::MAX_LOTS).unwrap() {
            position.add_bonded_lot(height, &Quantity::one()).unwrap();
            position.bonded = height.into();
        }
        let before = position.clone();
        assert!(position.add_bonded_lot(100, &Quantity::one()).is_err());
        assert!(position.take_bonded_lots(&100u64.into()).is_err());
        assert_eq!(position, before);
        position.coalesce_bonded_lots(2..=3).unwrap();
        assert_eq!(position.lots[&1], Quantity::one());
        assert!(!position.lots.contains_key(&2));
        assert_eq!(position.lots[&3], Quantity::from(2u64));
        assert_eq!(position.lots[&4], Quantity::one());
        position.add_bonded_lot(100, &Quantity::one()).unwrap();
        position.bonded = position.bonded.checked_add(&Quantity::one()).unwrap();
        position.validate_lots().unwrap();
        position.lots.insert(101, Quantity::one());
        position.bonded = position.bonded.checked_add(&Quantity::one()).unwrap();
        assert!(position.validate_lots().is_err());
    }

    #[test]
    fn malformed_lots_cannot_be_deposited_or_restored_even_when_the_total_matches() {
        for (start, amount) in [
            (0, Quantity::one()),
            (1, Quantity::zero()),
            (1, "0.0000000001".parse().unwrap()),
        ] {
            let mut position = share();
            assert!(position.add_bonded_lot(start, &amount).is_err());
            assert!(position.lots.is_empty());
            position.bonded = amount.clone();
            position.lots.insert(start, amount);
            assert!(position.validate_lots().is_err());
        }
        let mut position = share();
        position.lots.insert(1, Quantity::one());
        position.bonded = 2_u64.into();
        assert!(position.validate_lots().is_err());
    }
}
