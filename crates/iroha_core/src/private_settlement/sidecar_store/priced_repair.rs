//! Offline repair from an independently opened, restricted store.
//!
//! The source may be a local sealed backup or a same-committee peer's
//! snapshot brought over an authenticated, confidential operator channel.
//! Only files named by the destination's independent inventory are eligible.
//! No request path exposes raw custody material or permits remote repair.

use super::*;
use crate::private_settlement::sidecar_store::{
    INVENTORY_DIRECTORY, SIDECAR_STAGING_DIRECTORY_V1, acquire_sidecar_store_lease_v1,
    acquire_sidecar_store_writer_lock_v1, inventory::repair_pins, reconcile_sidecar_staging_v1,
};
use iroha_data_model::nexus::PricedBundleIdV1;
use std::path::Path;
use zeroize::Zeroizing;

const MATERIAL_LIMIT: u64 = PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1;
type RecordBytes = Zeroizing<Vec<u8>>;

/// Reject unsafe or unreadable objects as corruption, never as absence.
fn existing(
    directory: Option<&PrivateDirectory>,
    name: &str,
    limit: u64,
) -> Result<Option<RecordBytes>, Error> {
    let Some(directory) = directory else {
        return Ok(None);
    };
    match directory.open_read(name) {
        Ok(_) => read_private_journal_bytes_v1(directory, name, limit).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            validate_sidecar_target_v1(directory, name, false)?;
            Ok(None)
        }
        Err(_) => Err(Error::Corrupt),
    }
}

impl PrivateSettlementFileSidecarStoreV1 {
    /// Restore missing files for one already-held priced leg before opening
    /// its store. Returns the number of files created. Exact retries write
    /// nothing. The normal store opener still verifies every obligation.
    ///
    /// The caller must own both restricted stores, obtaining the source
    /// over an authenticated, confidential channel. The target must be idle.
    /// The target inventory, never the source, selects the precise bytes.
    /// A staged vote is restored only if its full frame matches, including
    /// its verification height and registration status. A peer with a
    /// different staged result cannot replace an original local backup.
    ///
    /// # Errors
    ///
    /// Refuses an absent, ambiguous or transitional inventory entry, an
    /// occupied writer lease, an incompatible donor, a damaged existing
    /// file or any storage failure. No existing record is ever replaced.
    pub fn repair_priced_custody_from_v1(
        root: impl AsRef<Path>,
        donor: &Self,
        bundle: PricedBundleIdV1,
        ordinal: u8,
    ) -> Result<usize, Error> {
        let root = PrivateDirectory::open(root).map_err(|_| Error::Corrupt)?;
        let _lease = acquire_sidecar_store_lease_v1(root.path().to_owned())?;
        let staging = root
            .open_child(SIDECAR_STAGING_DIRECTORY_V1)
            .map_err(|_| Error::Corrupt)?;
        let writer = acquire_sidecar_store_writer_lock_v1(&staging)?;
        let inventory = root
            .open_child(INVENTORY_DIRECTORY)
            .map_err(|_| Error::Corrupt)?;
        let key = priced_staged_leg_key_v1(bundle.0, ordinal);
        let pins = repair_pins(&root, &inventory, key)?;
        let directory = root
            .open_child_optional(PRICED_DIRECTORY_V1)
            .map_err(|_| Error::Corrupt)?;
        let records = donor.missing_priced_records_v1(directory.as_ref(), key, pins)?;
        if records.is_empty() {
            return Ok(0);
        }
        // A crashed previous repair may have left an unpublished extent.
        // The independent inventory is complete and stable before cleanup.
        validate_sidecar_writer_v1(&staging, &writer)?;
        reconcile_sidecar_staging_v1(&root, &staging)?;
        let directory = match directory {
            Some(directory) => directory,
            None => {
                let directory = root
                    .create_child(PRICED_DIRECTORY_V1)
                    .map_err(|_| Error::Backend)?;
                root.sync().map_err(|_| Error::Backend)?;
                directory
            }
        };
        for (name, bytes) in &records {
            validate_sidecar_writer_v1(&staging, &writer)?;
            if repair_pins(&root, &inventory, key)? != pins {
                return Err(Error::Corrupt);
            }
            validate_sidecar_target_v1(&directory, name, false)?;
            directory
                .write_atomic_from_staging(&staging, name, bytes, PublishMode::CreateNew)
                .map_err(|_| Error::Backend)?;
            validate_sidecar_writer_v1(&staging, &writer)?;
            if read_private_journal_bytes_v1(&directory, name, bytes.len() as u64)?.as_slice()
                != bytes.as_slice()
            {
                return Err(Error::Corrupt);
            }
        }
        Ok(records.len())
    }

    /// Check the complete pair and optional staged result before the first
    /// write. Shared evidence precedes its dependents on every crash prefix.
    fn missing_priced_records_v1(
        &self,
        target: Option<&PrivateDirectory>,
        key: Hash,
        (local_pin, prepare_pin): (Hash, Option<Hash>),
    ) -> Result<Vec<(String, RecordBytes)>, Error> {
        let state = self.state.lock().map_err(|_| Error::Backend)?;
        ensure_healthy_v1(&state)?;
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
        let source = state
            .priced
            .directory
            .as_ref()
            .ok_or(Error::InvalidTransition)?;
        let held = state
            .priced
            .held
            .get(&key)
            .ok_or(Error::InvalidTransition)?;
        if held.file_digest != local_pin {
            return Err(Error::Conflict);
        }
        state.inventory.check_priced(
            &self.inventory_directory,
            PricedRecordV1::Local(key),
            local_pin,
        )?;
        let address = held.body.shared_evidence_digest;
        let shared_name = priced_file_name_v1(address, PRICED_SHARED_EVIDENCE_EXTENSION_V1);
        let local_name = priced_file_name_v1(key, PRICED_LOCAL_EXTENSION_V1);
        let staged_name = priced_file_name_v1(key, PRICED_STAGED_PREPARE_EXTENSION_V1);
        let shared = read_private_journal_bytes_v1(source, &shared_name, MATERIAL_LIMIT)?;
        let local = read_private_journal_bytes_v1(source, &local_name, MATERIAL_LIMIT)?;
        let envelope = norito::decode_canonical::<DurablePricedSharedEvidenceV1>(&shared)
            .map_err(|_| Error::Corrupt)?;
        if Hash::new(local.as_slice()) != local_pin
            || envelope.magic != PRICED_SHARED_EVIDENCE_MAGIC_V1
            || envelope.version != PRICED_RECORD_VERSION_V1
            || envelope.evidence.digest().map_err(|_| Error::Corrupt)? != address
            || norito::canonical_frame_len(&envelope.evidence).map_err(|_| Error::Corrupt)? as u64
                != u64::from(held.body.shared_bytes)
        {
            return Err(Error::Corrupt);
        }
        let mut records = Vec::with_capacity(3);
        for (name, bytes) in [(shared_name, shared), (local_name, local)] {
            match existing(target, &name, MATERIAL_LIMIT)? {
                Some(current) if current.as_slice() != bytes.as_slice() => {
                    return Err(Error::Corrupt);
                }
                Some(_) => (),
                None => records.push((name, bytes)),
            }
        }
        let original = existing(target, &staged_name, PRICED_STAGED_PREPARE_MAX_BYTES_V1)?;
        match (original, prepare_pin) {
            (None, None) => (),
            (Some(bytes), Some(pin)) if Hash::new(bytes.as_slice()) == pin => (),
            (None, Some(pin)) => {
                state.inventory.check_priced(
                    &self.inventory_directory,
                    PricedRecordV1::Prepare(key),
                    pin,
                )?;
                let bytes = read_private_journal_bytes_v1(
                    source,
                    &staged_name,
                    PRICED_STAGED_PREPARE_MAX_BYTES_V1,
                )?;
                if Hash::new(bytes.as_slice()) != pin {
                    return Err(Error::Corrupt);
                }
                records.push((staged_name, bytes));
            }
            _ => return Err(Error::Corrupt),
        }
        Ok(records)
    }
}
