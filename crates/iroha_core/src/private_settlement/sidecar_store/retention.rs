//! Reclaim priced custody only after its inclusive signed deadline.
//! Delete dependent records first so every crash prefix is recoverable.

use super::*;
use std::collections::BTreeSet;

fn remove_priced_v1(
    directory: &PrivateDirectory,
    key: Hash,
    extension: &str,
    validate: impl Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let name = priced_file_name_v1(key, extension);
    validate()?;
    validate_sidecar_target_v1(directory, &name, true)?;
    if !directory
        .remove_private(&name)
        .map_err(|_| Error::Backend)?
    {
        return Err(Error::Corrupt);
    }
    directory.sync().map_err(|_| Error::Backend)?;
    validate()
}

impl PricedCustodyIndexV1 {
    /// Resume the durable deletion intent, including the prefix in which
    /// only the local payment remains. Shared evidence is collected separately.
    pub(in crate::private_settlement::sidecar_store) fn finish_deletion(
        &mut self,
        accounting: &mut super::super::SidecarAccountingV1,
        key: Hash,
        validate: impl Fn() -> Result<(), Error>,
    ) -> Result<(), Error> {
        let Some(held) = self.held.get(&key) else {
            return Ok(());
        };
        let directory = self.directory.as_ref().ok_or(Error::Corrupt)?;
        if &material::read_priced_local_v1(directory, key)? != held {
            return Err(Error::Corrupt);
        }
        let length = *self
            .shared
            .get(&held.body.shared_evidence_digest)
            .ok_or(Error::Corrupt)?;
        if let Some(verified) = self.staged.get(&key) {
            let bytes = encode_priced_staged_record_v1(
                verified,
                held.pin()?,
                self.registered.contains(&key),
            )?;
            let on_disk = read_private_journal_bytes_v1(
                directory,
                &priced_file_name_v1(key, PRICED_STAGED_PREPARE_EXTENSION_V1),
                PRICED_STAGED_PREPARE_MAX_BYTES_V1,
            )?;
            if bytes.as_slice() != on_disk.as_slice() {
                return Err(Error::Corrupt);
            }
            remove_priced_v1(
                directory,
                key,
                PRICED_STAGED_PREPARE_EXTENSION_V1,
                &validate,
            )?;
            self.canonical_bytes = self
                .canonical_bytes
                .checked_sub(bytes.len() as u64)
                .ok_or(Error::Corrupt)?;
            self.staged.remove(&key);
        }
        remove_priced_v1(directory, key, PRICED_LOCAL_EXTENSION_V1, validate)?;
        accounting.release(
            &held.sponsor,
            !self.registered.remove(&key),
            false,
            held.charge_bytes(length)?,
        )?;
        self.canonical_bytes = self
            .canonical_bytes
            .checked_sub(held.bytes)
            .ok_or(Error::Corrupt)?;
        self.held.remove(&key);
        Ok(())
    }
}

impl PrivateSettlementFileSidecarStoreV1 {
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
        state.inventory.change_priced(
            self,
            key,
            held.file_digest,
            PricedInventoryV1::Writing(Some(Hash::new(&old)), Hash::new(&bytes)),
            || {
                directory
                    .write_atomic_from_staging(&self.staging, &name, &bytes, PublishMode::Replace)
                    .map_err(|_| Error::Backend)
            },
        )?;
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
        if index.directory.is_none() {
            return Ok(0);
        }
        let expired: Vec<_> = index
            .held
            .iter()
            .filter(|(_, held)| height > held.body.local.retention_until_height)
            .map(|(key, _)| *key)
            .collect();
        // Never remove a shared file while an in-flight admission may be
        // relying on its already charged bytes. A later pass collects orphans.
        state.poisoned = true;
        for &key in &expired {
            let held = index.held.get(&key).ok_or(Error::Corrupt)?;
            let stage = index.stage_pin(key, held)?;
            state.inventory.change_priced(
                self,
                key,
                held.file_digest,
                PricedInventoryV1::Deleting(stage),
                || {
                    index.finish_deletion(&mut state.accounting, key, || {
                        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)
                    })
                },
            )?;
        }
        if index.pending.is_empty() {
            let directory = index.directory.as_ref().ok_or(Error::Corrupt)?;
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
                remove_priced_v1(directory, key, PRICED_SHARED_EVIDENCE_EXTENSION_V1, || {
                    validate_sidecar_writer_v1(&self.staging, &self.writer_lock)
                })?;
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
