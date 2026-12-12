//! Exact custody obligations for certified, nonterminal sidecars.

use super::{
    Hash, PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1, PrivateDirectory,
    PrivateSettlementSidecarLifecycleV1, PrivateSettlementSidecarStoreErrorV1 as Error,
    PublishMode, SIDECAR_STAGING_DIRECTORY_V1, SidecarStoreStateV1, read_private_journal_bytes_v1,
    reconcile_sidecar_staging_v1,
};
use indexmap::{IndexMap, IndexSet};
use norito::codec::{Decode, Encode};

pub(super) const INVENTORY_SIZE: &str = ".inventory-size";
pub(super) const INVENTORY_DIRECTORY: &str = ".inventory";
// Both canonical frame types have fixed maximum size independent of the live set.
const MAX_FRAME_BYTES: u64 = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_settlement::sidecar_store::SidecarInventorySlotV1")]
pub(super) enum SidecarInventorySlotV1 {
    Vacant,
    Creating(Hash),
    Held(Hash),
    // The leg key and the digest of its exact canonical payment file.
    Priced(Hash, Hash, PricedInventoryV1),
}

/// A write intent pins both sides of the single atomic APQ1 rename. Only a
/// deletion authorized after expiry may lose a previously acknowledged file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Encode, Decode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_settlement::sidecar_store::PricedInventoryV1")]
pub(super) enum PricedInventoryV1 {
    Creating,
    Held(Option<Hash>),
    Writing(Option<Hash>, Hash),
    Deleting(Option<Hash>),
}

#[derive(Default, Debug)]
pub(super) struct InventoryIndex {
    size: u32,
    free: Vec<u32>,
    held: IndexMap<Hash, u32>,
    priced: IndexMap<Hash, u32>,
}

fn publish<T: norito::NoritoSerialize>(
    directory: &PrivateDirectory,
    staging: &PrivateDirectory,
    name: &str,
    value: &T,
    mode: PublishMode,
) -> Result<(), Error> {
    let bytes = norito::encode_canonical(value).map_err(|_| Error::Backend)?;
    directory
        .write_atomic_from_staging(staging, name, &bytes, mode)
        .map_err(|_| Error::Backend)
}

fn read_slot(directory: &PrivateDirectory, slot: u32) -> Result<SidecarInventorySlotV1, Error> {
    let bytes = read_private_journal_bytes_v1(directory, &slot.to_string(), MAX_FRAME_BYTES)?;
    norito::decode_canonical(&bytes).map_err(|_| Error::Corrupt)
}

fn replace_slot(
    directory: &PrivateDirectory,
    staging: &PrivateDirectory,
    slot: u32,
    expected: SidecarInventorySlotV1,
    next: SidecarInventorySlotV1,
) -> Result<(), Error> {
    if read_slot(directory, slot)? != expected {
        return Err(Error::Corrupt);
    }
    publish(
        directory,
        staging,
        &slot.to_string(),
        &next,
        PublishMode::Replace,
    )
}

fn read_size(root: &PrivateDirectory) -> Result<u32, Error> {
    let bytes = read_private_journal_bytes_v1(root, INVENTORY_SIZE, MAX_FRAME_BYTES)?;
    let count: u32 = norito::decode_canonical(&bytes).map_err(|_| Error::Corrupt)?;
    if count as usize > PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1 {
        return Err(Error::Corrupt);
    }
    Ok(count)
}

/// Publishing size zero before creating the directory distinguishes interrupted
/// initialization from losing the inventory of an already initialized store.
pub(super) fn open(
    root: &PrivateDirectory,
    staging: &PrivateDirectory,
) -> Result<(PrivateDirectory, u32), Error> {
    if let Some(directory) = root
        .open_child_optional(INVENTORY_DIRECTORY)
        .map_err(|_| Error::Corrupt)?
    {
        return Ok((directory, read_size(root)?));
    }
    let names = root.entries(2).map_err(|_| Error::Corrupt)?;
    if !names
        .iter()
        .all(|name| name == SIDECAR_STAGING_DIRECTORY_V1 || name == INVENTORY_SIZE)
    {
        return Err(Error::Corrupt);
    }
    let has_size = names.iter().any(|name| name == INVENTORY_SIZE);
    if has_size && read_size(root)? != 0 {
        return Err(Error::Corrupt);
    }
    reconcile_sidecar_staging_v1(root, staging)?;
    if has_size {
        // The previous opener may have stopped after rename but before sync.
        root.sync().map_err(|_| Error::Backend)?;
    } else {
        publish(
            root,
            staging,
            INVENTORY_SIZE,
            &0_u32,
            PublishMode::CreateNew,
        )?;
    }
    let directory = root
        .create_child(INVENTORY_DIRECTORY)
        .map_err(|_| Error::Backend)?;
    root.sync().map_err(|_| Error::Backend)?;
    Ok((directory, 0))
}

impl InventoryIndex {
    pub(super) fn ensure_slot_available(&self) -> Result<(), Error> {
        if self.free.is_empty()
            && self.size as usize >= PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1
        {
            return Err(Error::CapacityExceeded);
        }
        Ok(())
    }

    /// Verify every allocated slot and every decoded record before repairing an
    /// interrupted create or terminal release. An absent Held subject is a fault.
    pub(super) fn recover(
        root: &PrivateDirectory,
        directory: &PrivateDirectory,
        staging: &PrivateDirectory,
        size: u32,
        state: &mut SidecarStoreStateV1,
    ) -> Result<Self, Error> {
        use PricedInventoryV1 as Phase;
        use SidecarInventorySlotV1::{Creating, Held, Priced, Vacant};
        let limit = size as usize;
        let names = directory.entries(limit + 1).map_err(|_| Error::Corrupt)?;
        // One additional Vacant slot can precede the durable size increase.
        let orphan = names.len() == limit + 1;
        if names.len() < limit
            || (orphan
                && (limit == PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1
                    || read_slot(directory, size)? != Vacant))
        {
            return Err(Error::Corrupt);
        }
        let mut index = Self {
            size,
            ..Self::default()
        };
        let mut seen = IndexSet::new();
        let mut priced_seen = IndexSet::new();
        let mut payments = state.priced.inventory_pins()?;
        let mut repair = None;
        for slot in 0..size {
            let current = read_slot(directory, slot)?;
            let next = match current {
                Vacant => Vacant,
                Priced(key, payment, phase) => {
                    if !priced_seen.insert(key) {
                        return Err(Error::Corrupt);
                    }
                    let actual = payments.remove(&key);
                    let held = |stage| Priced(key, payment, Phase::Held(stage));
                    match (phase, actual) {
                        (Phase::Creating | Phase::Deleting(_), None) => Vacant,
                        (_, Some((digest, _))) if digest != payment => return Err(Error::Corrupt),
                        (Phase::Creating, Some((_, None))) => held(None),
                        (Phase::Held(expected), Some((_, stage))) if expected == stage => current,
                        (Phase::Writing(old, new), Some((_, stage)))
                            if stage == old || stage == Some(new) =>
                        {
                            held(stage)
                        }
                        // Deletion removes the stage before its payment.
                        (Phase::Deleting(expected), Some((_, stage)))
                            if stage.is_none() || stage == expected =>
                        {
                            Vacant
                        }
                        _ => return Err(Error::Corrupt),
                    }
                }
                Creating(digest) | Held(digest) => {
                    if !seen.insert(digest) {
                        return Err(Error::Corrupt);
                    }
                    match (current, state.index.get(&digest).map(|row| row.lifecycle)) {
                        (Creating(_), None) => Vacant,
                        (Creating(_), Some(PrivateSettlementSidecarLifecycleV1::Collecting)) => {
                            Held(digest)
                        }
                        (Held(_), Some(phase)) if phase.is_terminal() => Vacant,
                        (Held(_), Some(_)) => Held(digest),
                        _ => return Err(Error::Corrupt),
                    }
                }
            };
            if current != next && (orphan || repair.replace((slot, current, next)).is_some()) {
                return Err(Error::Corrupt);
            }
            match next {
                Held(digest) => {
                    index.held.insert(digest, slot);
                }
                Priced(key, _, Phase::Held(_)) => {
                    index.priced.insert(key, slot);
                }
                Vacant => index.free.push(slot),
                _ => return Err(Error::Corrupt),
            }
        }
        if !payments.is_empty()
            || state.index.iter().any(|(digest, row)| {
                !row.lifecycle.is_terminal() && !index.held.contains_key(digest)
            })
        {
            return Err(Error::Corrupt);
        }
        // A damaged committed inventory preserves the unpublished extent for
        // operator recovery. Clean staging before using it to complete a prefix.
        reconcile_sidecar_staging_v1(root, staging)?;
        if let Some((slot, current, next)) = repair {
            if let Priced(key, _, Phase::Deleting(_)) = current {
                // The opener still holds the exclusive lease. Finish only
                // after validating all slots and syncing the observed files.
                state
                    .priced
                    .finish_deletion(&mut state.accounting, key, || Ok(()))?;
            }
            replace_slot(directory, staging, slot, current, next)?;
        }
        if orphan
            && !directory
                .remove_private(size.to_string())
                .map_err(|_| Error::Backend)?
        {
            return Err(Error::Corrupt);
        }
        Ok(index)
    }

    /// Grow only at the high-water mark. Slots remain allocated and are reused.
    pub(super) fn begin_create(
        &mut self,
        root: &PrivateDirectory,
        directory: &PrivateDirectory,
        staging: &PrivateDirectory,
        digest: Hash,
    ) -> Result<u32, Error> {
        use SidecarInventorySlotV1::{Creating, Vacant};
        if self.held.contains_key(&digest) {
            return Err(Error::Corrupt);
        }
        let slot = self.allocate(root, directory, staging)?;
        replace_slot(directory, staging, slot, Vacant, Creating(digest))?;
        Ok(slot)
    }

    fn allocate(
        &mut self,
        root: &PrivateDirectory,
        directory: &PrivateDirectory,
        staging: &PrivateDirectory,
    ) -> Result<u32, Error> {
        use SidecarInventorySlotV1::Vacant;
        self.ensure_slot_available()?;
        let slot = if let Some(slot) = self.free.pop() {
            slot
        } else {
            let slot = self.size;
            if read_size(root)? != slot {
                return Err(Error::Corrupt);
            }
            publish(
                directory,
                staging,
                &slot.to_string(),
                &Vacant,
                PublishMode::CreateNew,
            )?;
            self.size = slot + 1;
            publish(
                root,
                staging,
                INVENTORY_SIZE,
                &self.size,
                PublishMode::Replace,
            )?;
            slot
        };
        Ok(slot)
    }

    /// The caller holds the poisoned store mutex until both the record and
    /// its inventory acknowledgement are durable. A failure requires reopen.
    pub(super) fn change_priced(
        &mut self,
        store: &super::PrivateSettlementFileSidecarStoreV1,
        key: Hash,
        payment: Hash,
        phase: PricedInventoryV1,
        write: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        use PricedInventoryV1 as Phase;
        use SidecarInventorySlotV1::{Priced, Vacant};
        let directory = &store.inventory_directory;
        let staging = &store.staging;
        let held = |stage| Priced(key, payment, Phase::Held(stage));
        super::validate_sidecar_writer_v1(staging, &store.writer_lock)?;
        let (slot, before, after) = match phase {
            Phase::Creating if !self.priced.contains_key(&key) => (
                self.allocate(&store.root, directory, staging)?,
                Vacant,
                held(None),
            ),
            Phase::Writing(old, next) => (
                *self.priced.get(&key).ok_or(Error::Corrupt)?,
                held(old),
                held(Some(next)),
            ),
            Phase::Deleting(old) => (
                *self.priced.get(&key).ok_or(Error::Corrupt)?,
                held(old),
                Vacant,
            ),
            _ => return Err(Error::Corrupt),
        };
        let intent = Priced(key, payment, phase);
        replace_slot(directory, staging, slot, before, intent)?;
        write()?;
        super::validate_sidecar_writer_v1(staging, &store.writer_lock)?;
        replace_slot(directory, staging, slot, intent, after)?;
        super::validate_sidecar_writer_v1(staging, &store.writer_lock)?;
        if after == Vacant {
            self.priced.swap_remove(&key);
            self.free.push(slot);
        } else {
            self.priced.insert(key, slot);
        }
        Ok(())
    }

    pub(super) fn acknowledge(
        &mut self,
        directory: &PrivateDirectory,
        staging: &PrivateDirectory,
        slot: u32,
        digest: Hash,
    ) -> Result<(), Error> {
        use SidecarInventorySlotV1::{Creating, Held};
        replace_slot(directory, staging, slot, Creating(digest), Held(digest))?;
        self.held.insert(digest, slot);
        Ok(())
    }

    pub(super) fn release(
        &mut self,
        directory: &PrivateDirectory,
        staging: &PrivateDirectory,
        digest: Hash,
    ) -> Result<(), Error> {
        use SidecarInventorySlotV1::{Held, Vacant};
        let slot = self.held.swap_remove(&digest).ok_or(Error::Corrupt)?;
        replace_slot(directory, staging, slot, Held(digest), Vacant)?;
        self.free.push(slot);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::private_settlement::{
        PrivateSettlementAvailabilityErrorV1, PrivateSettlementAvailabilitySignerV1,
        PrivateSettlementFileSidecarStoreV1,
        sidecar_store::{
            fault_tests::cut,
            tests::{provisional_material_fixture, sidecar_fixture},
        },
    };

    #[test]
    fn priced_inventory_slots_round_trip_within_the_shared_read_bound() {
        let payment = Hash::new(b"payment");
        let key = Hash::new(b"leg");
        let old = Hash::new(b"stage");
        let new = Hash::new(b"registered");
        use PricedInventoryV1::{Creating, Deleting, Held, Writing};
        for phase in [
            Creating,
            Held(None),
            Held(Some(old)),
            Writing(None, old),
            Writing(Some(old), new),
            Deleting(None),
            Deleting(Some(new)),
        ] {
            let slot = SidecarInventorySlotV1::Priced(key, payment, phase);
            let bytes = norito::encode_canonical(&slot).unwrap();
            assert!(
                (bytes.len() as u64) <= MAX_FRAME_BYTES,
                "{phase:?} exceeds the read limit"
            );
            assert_eq!(
                norito::decode_canonical::<SidecarInventorySlotV1>(&bytes).unwrap(),
                slot
            );
        }
    }

    #[test]
    fn full_inventory_refuses_before_publication_or_signing_and_keeps_store_healthy() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("capacity");
        let store = PrivateSettlementFileSidecarStoreV1::open(&root, Default::default()).unwrap();
        let fixture = sidecar_fixture();
        let material = provisional_material_fixture(&fixture);
        let height = fixture.sidecar.stored_at_height;
        let signer =
            PrivateSettlementAvailabilitySignerV1::new(fixture.validator_keys[0].clone()).unwrap();
        // Isolate the inventory limit from the independent record-count limit.
        // A full allocator must refuse before consulting or modifying storage.
        let limit = u32::try_from(PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1).unwrap();
        store.state.lock().unwrap().inventory.size = limit;
        let (admission, events) = cut(1, || {
            store.store_provisional_unverified_for_tests(material.clone(), height)
        });
        assert_eq!(admission, Err(Error::CapacityExceeded));
        assert!(events.is_empty());
        assert!(store.state.lock().unwrap().pending.is_empty());
        // Signing consumes an admitted upload. Its write refuses the full
        // inventory before publication and before the signature, and the
        // refused upload releases its admission reservation.
        let upload = store
            .admit_provisional_unverified_for_tests(material.clone(), height)
            .unwrap();
        let (signature, events) = cut(1, || signer.persist_and_sign(upload, |_| Ok(())));
        assert!(matches!(
            signature,
            Err(PrivateSettlementAvailabilityErrorV1::AdmissionRefused(
                Error::CapacityExceeded
            ))
        ));
        assert!(events.is_empty());
        assert!(store.state.lock().unwrap().pending.is_empty());
        store.state.lock().unwrap().inventory.size = 0;
        store
            .store_provisional_unverified_for_tests(material.clone(), height)
            .unwrap();
        store.state.lock().unwrap().inventory.size = limit;
        let (promoted, events) = cut(1, || store.promote(fixture.sidecar.clone()));
        assert_eq!(promoted, Err(Error::CapacityExceeded));
        assert!(events.is_empty());
        {
            let mut state = store.state.lock().unwrap();
            assert!(!state.poisoned);
            state.inventory.free.push(0);
            assert_eq!(state.inventory.ensure_slot_available(), Ok(()));
        }
        drop(store);
        let reopened =
            PrivateSettlementFileSidecarStoreV1::open(&root, Default::default()).unwrap();
        let upload = reopened
            .admit_provisional_unverified_for_tests(material, height)
            .unwrap();
        signer.persist_and_sign(upload, |_| Ok(())).unwrap();
        reopened.promote(fixture.sidecar).unwrap();
    }
}
