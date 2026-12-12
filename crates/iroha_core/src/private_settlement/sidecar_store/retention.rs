//! Reclaim priced custody only after its inclusive signed deadline.
//! Delete dependent records first so every crash prefix is recoverable.

use super::*;
use std::collections::BTreeSet;

impl PrivateSettlementFileSidecarStoreV1 {
    fn remove_priced_v1(
        &self,
        directory: &PrivateDirectory,
        key: Hash,
        extension: &str,
    ) -> Result<(), Error> {
        let name = priced_file_name_v1(key, extension);
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
        validate_sidecar_target_v1(directory, &name, true)?;
        if !directory
            .remove_private(&name)
            .map_err(|_| Error::Backend)?
        {
            return Err(Error::Corrupt);
        }
        directory.sync().map_err(|_| Error::Backend)?;
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)
    }

    /// Release the unbound quota only after the phase signer verified the
    /// registered barrier, both Prepare certificates and the matching local
    /// result. This does not shorten the promise or reduce physical usage.
    pub(in crate::private_settlement) fn record_priced_registration_v1(
        &self,
        verified: &PricedVerifiedLegV1,
        certificate: &iroha_data_model::nexus::PricedPhaseCertificateV1,
    ) -> Result<(), Error> {
        if &certificate.body != verified.prepare_body() {
            return Err(Error::Conflict);
        }
        let key = priced_staged_leg_key_v1(verified.bundle_id().0, verified.leg_ordinal());
        let mut guard = self.state.lock().map_err(|_| Error::Backend)?;
        let state = &mut *guard;
        ensure_healthy_v1(state)?;
        let index = &mut state.priced;
        if index.staged.get(&key) != Some(verified) {
            return Err(Error::InvalidTransition);
        }
        if index.registered.contains(&key) {
            return Ok(());
        }
        let directory = index.directory.as_ref().ok_or(Error::Corrupt)?;
        let held = index.held.get(&key).ok_or(Error::Corrupt)?;
        let shared = *index
            .shared
            .get(&held.body.shared_evidence_digest)
            .ok_or(Error::Corrupt)?;
        let charge = held.charge_bytes(shared)?;
        let name = priced_file_name_v1(key, PRICED_STAGED_PREPARE_EXTENSION_V1);
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
        validate_sidecar_target_v1(directory, &name, true)?;
        let old =
            read_private_journal_bytes_v1(directory, &name, PRICED_STAGED_PREPARE_MAX_BYTES_V1)?;
        let pin = held.pin()?;
        let bytes = encode_priced_staged_record_v1(verified, pin, true)?;
        if old.as_slice() != encode_priced_staged_record_v1(verified, pin, false)?.as_slice()
            || bytes.len() != old.len()
        {
            return Err(Error::Corrupt);
        }
        state.poisoned = true;
        directory
            .write_atomic_from_staging(&self.staging, &name, &bytes, PublishMode::Replace)
            .map_err(|_| Error::Backend)?;
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
        state
            .accounting
            .release(&held.sponsor, true, false, charge)?;
        index.registered.insert(key);
        state.poisoned = false;
        Ok(())
    }

    /// The caller holds the store mutex and supplies the authoritative height.
    /// One removal denotes a local promise, independent of physical deduplication.
    pub(in crate::private_settlement::sidecar_store) fn prune_priced_v1(
        &self,
        state: &mut SidecarStoreStateV1,
        height: u64,
    ) -> Result<usize, Error> {
        let index = &mut state.priced;
        let Some(directory) = index.directory.as_ref() else {
            return Ok(0);
        };
        let expired: Vec<_> = index
            .held
            .iter()
            .filter(|(_, held)| height > held.body.local.retention_until_height)
            .map(|(key, _)| *key)
            .collect();
        // Never remove a shared file while an in-flight admission may be
        // relying on its already charged bytes. A later pass collects orphans.
        state.poisoned = true;
        for key in &expired {
            let held = index.held.get(key).ok_or(Error::Corrupt)?;
            if &material::read_priced_local_v1(directory, *key)? != held {
                return Err(Error::Corrupt);
            }
            let length = *index
                .shared
                .get(&held.body.shared_evidence_digest)
                .ok_or(Error::Corrupt)?;
            if let Some(verified) = index.staged.get(key) {
                let bytes = encode_priced_staged_record_v1(
                    verified,
                    held.pin()?,
                    index.registered.contains(key),
                )?;
                let on_disk = read_private_journal_bytes_v1(
                    directory,
                    &priced_file_name_v1(*key, PRICED_STAGED_PREPARE_EXTENSION_V1),
                    PRICED_STAGED_PREPARE_MAX_BYTES_V1,
                )?;
                if bytes.as_slice() != on_disk.as_slice() {
                    return Err(Error::Corrupt);
                }
                self.remove_priced_v1(directory, *key, PRICED_STAGED_PREPARE_EXTENSION_V1)?;
                index.canonical_bytes = index
                    .canonical_bytes
                    .checked_sub(bytes.len() as u64)
                    .ok_or(Error::Corrupt)?;
                index.staged.remove(key);
            }
            self.remove_priced_v1(directory, *key, PRICED_LOCAL_EXTENSION_V1)?;
            state.accounting.release(
                &held.sponsor,
                !index.registered.remove(key),
                false,
                held.charge_bytes(length)?,
            )?;
            index.canonical_bytes = index
                .canonical_bytes
                .checked_sub(held.bytes)
                .ok_or(Error::Corrupt)?;
            index.held.remove(key);
        }
        if index.pending.is_empty() {
            let active: BTreeSet<_> = index
                .held
                .values()
                .map(|held| held.body.shared_evidence_digest)
                .collect();
            let orphaned: Vec<_> = index
                .shared
                .keys()
                .filter(|key| !active.contains(*key))
                .copied()
                .collect();
            for key in orphaned {
                self.remove_priced_v1(directory, key, PRICED_SHARED_EVIDENCE_EXTENSION_V1)?;
                let bytes = index.shared.remove(&key).ok_or(Error::Corrupt)?;
                index.canonical_bytes = index
                    .canonical_bytes
                    .checked_sub(bytes)
                    .ok_or(Error::Corrupt)?;
            }
        }
        state.poisoned = false;
        Ok(expired.len())
    }
}
