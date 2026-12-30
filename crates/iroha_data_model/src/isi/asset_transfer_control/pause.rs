//! Plan an outbound stop and its guarded reversal for a snapshot of asset holders.
//!
//! Submit each returned vector in **one** authorized transaction. Keep issuance
//! and admission closed from the holder snapshot through the post-commit read.
//! The caller must reconcile the holder set against supply. A snapshot cannot
//! stop a holder that is first funded later, nor does availability govern burns.
use super::{
    AccountId, AssetDefinitionId, AssetTransferAvailability, SetAssetTransferAvailability,
};
use crate::asset::{AssetTransferControlRecord, validate_asset_transfer_availability_reason};
use std::collections::BTreeMap;

/// An immutable pause intent. Retain the original observations through resume.
/// The native availability instructions carry the on-chain revision guards.
#[derive(Debug, Clone)]
pub struct AssetTransferPause {
    definition: AssetDefinitionId,
    reason: String,
    holders: BTreeMap<AccountId, AssetTransferControlRecord>,
}

impl AssetTransferPause {
    /// Capture every holder from one reconciled checkpoint, including previously
    /// disabled senders. Use an implicit initial record for an unconfigured account.
    ///
    /// # Errors
    /// Rejects empty, duplicate, inconsistent or irreversible input.
    pub fn new(
        definition: AssetDefinitionId,
        reason: String,
        observations: impl IntoIterator<Item = (AccountId, AssetTransferControlRecord)>,
    ) -> Result<Self, &'static str> {
        validate_asset_transfer_availability_reason(Some(&reason))
            .map_err(|_| "invalid transfer pause reason")?;
        let mut holders = BTreeMap::new();
        for (id, record) in observations {
            if record.asset_definition_id != definition
                || record.availability_revision == 0
                    && (!record.incoming_availability.is_enabled()
                        || !record.outgoing_availability.is_enabled()
                        || record.availability_reason.is_some())
                || !record.is_empty() && record.validate_canonical().is_err()
            {
                return Err("inconsistent transfer pause observation");
            }
            if record.outgoing_availability.is_enabled()
                && record.availability_revision.checked_add(2).is_none()
            {
                return Err("insufficient revisions for pause and resume");
            }
            if holders.insert(id, record).is_some() {
                return Err("duplicate holder in transfer pause");
            }
        }
        if holders.is_empty() {
            return Err("missing transfer pause holders");
        }
        Ok(Self {
            definition,
            reason,
            holders,
        })
    }

    /// Disable outgoing movement in canonical account order. Leave prior stops,
    /// incoming availability, holding limits, caps and blacklists alone. An empty
    /// vector means every observed sender was already disabled.
    #[must_use]
    pub fn pause(&self) -> Vec<SetAssetTransferAvailability> {
        self.holders
            .iter()
            .filter(|(_, old)| old.outgoing_availability.is_enabled())
            .map(|(id, old)| {
                SetAssetTransferAvailability::new(
                    id.clone(),
                    self.definition.clone(),
                    old.availability_revision,
                    old.incoming_availability,
                    AssetTransferAvailability::Disabled,
                    Some(self.reason.clone()),
                )
            })
            .collect()
    }

    /// Verify the committed pause against a new complete snapshot. Prepare a
    /// guarded restoration of exactly the directions changed by this intent.
    /// This never submits a transaction or releases a pre-existing stop.
    ///
    /// # Errors
    /// Refuses any missing, duplicate, additional, unpaused or superseded holder.
    pub fn resume(
        &self,
        observations: impl IntoIterator<Item = (AccountId, AssetTransferControlRecord)>,
    ) -> Result<Vec<SetAssetTransferAvailability>, &'static str> {
        let current = Self::new_snapshot(observations)?;
        if self.holders.len() != current.len() {
            return Err("transfer pause holder set changed");
        }
        let mut changes = Vec::new();
        for (id, old) in &self.holders {
            let now = current.get(id).ok_or("missing transfer pause holder")?;
            let changed = old.outgoing_availability.is_enabled();
            let reason = if changed {
                Some(&self.reason)
            } else {
                old.availability_reason.as_ref()
            };
            if now.asset_definition_id != self.definition
                || now.availability_revision != old.availability_revision + u64::from(changed)
                || now.incoming_availability != old.incoming_availability
                || now.outgoing_availability.is_enabled()
                || now.availability_reason.as_ref() != reason
            {
                return Err("transfer pause not confirmed at the expected revision");
            }
            if changed {
                changes.push(SetAssetTransferAvailability::new(
                    id.clone(),
                    self.definition.clone(),
                    now.availability_revision,
                    old.incoming_availability,
                    old.outgoing_availability,
                    old.availability_reason.clone(),
                ));
            }
        }
        Ok(changes)
    }

    fn new_snapshot(
        observations: impl IntoIterator<Item = (AccountId, AssetTransferControlRecord)>,
    ) -> Result<BTreeMap<AccountId, AssetTransferControlRecord>, &'static str> {
        let mut current = BTreeMap::new();
        for (id, record) in observations {
            if current.insert(id, record).is_some() {
                return Err("duplicate transfer pause observation");
            }
        }
        Ok(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prelude::KeyPair;

    fn definition() -> AssetDefinitionId {
        let mut id = [1; 16];
        id[6] = 0x40;
        id[8] = 0x80;
        AssetDefinitionId::from_uuid_bytes(id).unwrap()
    }

    fn actor() -> AccountId {
        AccountId::new(KeyPair::random().public_key().clone())
    }

    #[test]
    fn prior_stops_and_other_directions_survive_pause_and_resume() {
        let a = actor();
        let b = actor();
        let mut first = AssetTransferControlRecord::new(definition());
        first.incoming_availability = AssetTransferAvailability::Disabled;
        first.availability_revision = 4;
        first.availability_reason = Some("incoming review".into());
        let mut second = first.clone();
        second.outgoing_availability = AssetTransferAvailability::Disabled;
        let plan = AssetTransferPause::new(
            definition(),
            "scheduled stop".into(),
            [(a.clone(), first.clone()), (b.clone(), second.clone())],
        )
        .unwrap();
        let stop = plan.pause();
        assert_eq!(stop.len(), 1);
        assert_eq!(stop[0].account_id, a);
        assert_eq!(stop[0].expected_revision, 4);
        assert_eq!(stop[0].incoming, AssetTransferAvailability::Disabled);
        assert_eq!(stop[0].outgoing, AssetTransferAvailability::Disabled);
        let mut paused = first.clone();
        paused.availability_reason.clone_from(&stop[0].reason);
        paused.availability_revision += 1;
        paused.outgoing_availability = stop[0].outgoing;
        let restore = plan.resume([(b, second), (a.clone(), paused)]).unwrap();
        assert_eq!(restore.len(), 1);
        assert_eq!(restore[0].expected_revision, 5);
        assert_eq!(restore[0].account_id, a);
        assert_eq!(restore[0].reason, first.availability_reason);
        assert_eq!(restore[0].incoming, AssetTransferAvailability::Disabled);
        assert_eq!(restore[0].outgoing, AssetTransferAvailability::Enabled);
        for instruction in stop.into_iter().chain(restore) {
            let wire = norito::to_bytes(&instruction).unwrap();
            let decoded: SetAssetTransferAvailability = norito::decode_from_bytes(&wire).unwrap();
            assert_eq!(decoded, instruction);
        }
    }

    #[test]
    fn partial_stale_and_unconfirmed_sets_cannot_resume() {
        let a = actor();
        let b = actor();
        let blank = AssetTransferControlRecord::new(definition());
        let initial = [(a.clone(), blank.clone()), (b.clone(), blank.clone())];
        let plan = AssetTransferPause::new(definition(), "hold".into(), initial.clone()).unwrap();
        let reversed = [initial[1].clone(), initial[0].clone()];
        let reverse = AssetTransferPause::new(definition(), "hold".into(), reversed).unwrap();
        assert_eq!(plan.pause(), reverse.pause());
        assert!(plan.resume(initial).is_err());
        let mut held = blank;
        held.outgoing_availability = AssetTransferAvailability::Disabled;
        held.availability_revision = 1;
        held.availability_reason = Some("hold".into());
        let one = (a, held.clone());
        assert!(plan.resume([one.clone()]).is_err());
        assert!(plan.resume([one.clone(), one.clone()]).is_err());
        assert!(plan.resume([one.clone(), (actor(), held.clone())]).is_err());
        let mut stale = held.clone();
        stale.availability_revision += 2;
        assert!(plan.resume([one.clone(), (b.clone(), stale)]).is_err());
        held.availability_reason = Some("independent stop".into());
        assert!(plan.resume([one, (b, held)]).is_err());
    }

    #[test]
    fn malformed_and_exhausted_snapshots_are_refused() {
        let mut row = (actor(), AssetTransferControlRecord::new(definition()));
        assert!(AssetTransferPause::new(definition(), "stop".into(), []).is_err());
        assert!(AssetTransferPause::new(definition(), " ".into(), [row.clone()]).is_err());
        assert!(
            AssetTransferPause::new(definition(), "stop".into(), [row.clone(), row.clone()])
                .is_err()
        );
        row.1.availability_revision = u64::MAX - 1;
        assert!(AssetTransferPause::new(definition(), "stop".into(), [row]).is_err());
    }
}
