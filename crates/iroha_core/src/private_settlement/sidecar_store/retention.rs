//! Reclaim priced custody only after its inclusive signed deadline.
//! Delete dependent records first so every crash prefix is recoverable.

use super::*;
use crate::{
    private_swap::{
        committee::PricedVerifiedLegKeysV1, protocol::verify_priced_prepare_barrier_v1,
    },
    state::{State, StateReadOnly as _, StorageReadOnly as _, WorldReadOnly as _},
};
use iroha_data_model::nexus::{PricedBundleStateV1, PricedPrepareBarrierV1};
use std::{collections::BTreeSet, ops::Bound};

impl PrivateSettlementFileSidecarStoreV1 {
    /// Reconcile a bounded page of locally staged Prepare results against
    /// committed registrations, receipts and releases. A quorum may complete
    /// without requesting every Prepare signer's Commit. Such a signer still
    /// owes custody but should no longer charge the sponsor for unbound work.
    /// No committee signature or ledger mutation occurs here.
    ///
    /// # Errors
    ///
    /// Rejects an invalid scan bound, an impossible committed registration,
    /// a corrupted journal or a durable update failure.
    pub fn reconcile_priced_registrations_v1(
        &self,
        state: &State,
        limit: usize,
    ) -> Result<usize, Error> {
        self.reconcile_priced_page_v1(limit, |verified| {
            // Never hold a State view while taking the store lock, reading
            // restricted files or verifying aggregate signatures.
            let view = state.view();
            let Some(row) = view
                .world()
                .priced_settlement_bundles()
                .get(&verified.bundle_id())
            else {
                return Ok(None);
            };
            let registered_at = match row {
                PricedBundleStateV1::Registered(row) => row.registered_at,
                PricedBundleStateV1::Completed(row) => row.registered_at,
                PricedBundleStateV1::Released(row) => row.registered_at,
            };
            let barrier = row.barrier();
            let intent = &barrier.manifest.intent;
            if intent.bundle_id != verified.bundle_id()
                || &intent.material.network_id != view.network_id()
                || registered_at.height
                    > u64::try_from(view.height()).map_err(|_| Error::Corrupt)?
                || registered_at.height > intent.material.expiry_height
            {
                return Err(Error::Corrupt);
            }
            Ok((verified.verified_at_height() <= registered_at.height).then(|| barrier.clone()))
        })
    }

    fn reconcile_priced_page_v1(
        &self,
        limit: usize,
        mut lookup: impl FnMut(&PricedVerifiedLegV1) -> Result<Option<PricedPrepareBarrierV1>, Error>,
    ) -> Result<usize, Error> {
        if limit == 0 || limit > PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1 {
            return Err(Error::ConfigurationInvalid);
        }
        let candidates = {
            let mut state = self.state.lock().map_err(|_| Error::Backend)?;
            ensure_healthy_v1(&state)?;
            let index = &mut state.priced;
            let start = index
                .reconciliation_cursor
                .map_or(Bound::Unbounded, Bound::Excluded);
            let mut page = index.staged.range((start, Bound::Unbounded)).peekable();
            let mut candidates = Vec::new();
            let mut last = None;
            for (&key, verified) in page.by_ref().take(limit) {
                last = Some(key);
                if !index.registered.contains(&key) {
                    candidates.push(verified.clone());
                }
            }
            index.reconciliation_cursor = if page.peek().is_some() { last } else { None };
            candidates
        };
        let mut matched = 0;
        for verified in candidates {
            let Some(barrier) = lookup(&verified)? else {
                continue;
            };
            let ordinal = verified.leg_ordinal();
            let slot = usize::from(ordinal);
            let certificate = barrier.prepares.get(slot).ok_or(Error::Corrupt)?;
            if verified.prepare_body() != &certificate.body {
                // A different manifest of this intent won the registration.
                // Keep our original promise and charge through its deadline.
                continue;
            }
            verify_priced_prepare_barrier_v1(&barrier).map_err(|_| Error::Corrupt)?;
            let (held, digest) = self.priced_material_v1(verified.bundle_id().0, ordinal)?;
            let address = barrier.manifest.shared_evidence_digest;
            if held.shared_evidence_digest != address
                || verified.shared_evidence_digest() != address
                || verified.local_leg_digest() != digest
                || verified.keys() != &PricedVerifiedLegKeysV1::from(&barrier.deltas[slot])
                || held.local.payload_digest != barrier.manifest.legs[slot].payload_digest
                || held.local.authority_digest != certificate.body.authority_digest
                || held.local.retention_until_height
                    <= barrier.manifest.intent.material.expiry_height
            {
                return Err(Error::Corrupt);
            }
            let shared = self
                .priced_shared_evidence_v1(address)?
                .ok_or(Error::Corrupt)?;
            if norito::canonical_frame_len(&shared).map_err(|_| Error::Corrupt)? as u64
                != u64::from(held.shared_bytes)
            {
                return Err(Error::Corrupt);
            }
            self.record_priced_registration_v1(&verified, certificate)?;
            matched += 1;
        }
        Ok(matched)
    }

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

    /// Release the unbound quota only after the signer or reconciler verified the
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
        ensure_healthy_v1(&guard)?;
        Self::commit_transition_v1(&mut guard, |state| {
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
            let old = read_private_journal_bytes_v1(
                directory,
                &name,
                PRICED_STAGED_PREPARE_MAX_BYTES_V1,
            )?;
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
                PricedRecordV1::Prepare(key),
                Some(Hash::new(old.as_slice())),
                Some(Hash::new(&bytes)),
                || {
                    directory
                        .write_atomic_from_staging(
                            &self.staging,
                            &name,
                            &bytes,
                            PublishMode::Replace,
                        )
                        .map_err(|_| Error::Backend)
                },
            )?;
            validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
            state
                .accounting
                .release(&held.sponsor, true, false, charge)?;
            index.registered.insert(key);
            state.poisoned = false;
            Ok(())
        })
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
                state.inventory.change_priced(
                    self,
                    PricedRecordV1::Prepare(*key),
                    Some(Hash::new(&bytes)),
                    None,
                    || self.remove_priced_v1(directory, *key, PRICED_STAGED_PREPARE_EXTENSION_V1),
                )?;
                index.canonical_bytes = index
                    .canonical_bytes
                    .checked_sub(bytes.len() as u64)
                    .ok_or(Error::Corrupt)?;
                index.staged.remove(key);
            }
            state.inventory.change_priced(
                self,
                PricedRecordV1::Local(*key),
                Some(held.file_digest),
                None,
                || self.remove_priced_v1(directory, *key, PRICED_LOCAL_EXTENSION_V1),
            )?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::private_swap::committee_tests::three_proof_tests::{
        ExchangeProofsV1, exchange_with_proofs, fixture_upload,
    };

    #[test]
    fn registration_reconciliation_is_paged_certified_and_persistent_without_commit() {
        let (fixture, evidence, audits) = exchange_with_proofs(ExchangeProofsV1::CustodyOnly);
        let barrier = fixture.seal(
            &fixture.market,
            evidence.manifest.clone(),
            evidence.deltas.clone(),
            [0, 1, 2],
        );
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("restricted");
        let open = || PrivateSettlementFileSidecarStoreV1::open(&root, Default::default()).unwrap();
        let store = open();
        let mut deadline = 0;
        for (slot, audit) in audits.iter().enumerate() {
            let request = evidence.request(slot);
            let (upload, body) = fixture_upload(&request, audit);
            let verified = PricedVerifiedLegV1::from_parts_for_store_tests_v1(
                barrier.prepares[slot].body,
                body.shared_evidence_digest,
                request.local.digest().unwrap(),
                PricedVerifiedLegKeysV1::from(&request.local.delta),
                barrier.manifest.intent.material.authority_context_height,
            );
            store.retain_priced_material_v1(&upload, body).unwrap();
            store
                .stage_priced_prepare_v1(&request.shared, &verified)
                .unwrap();
            deadline = body.local.retention_until_height;
        }
        assert_eq!(
            store.reconcile_priced_page_v1(0, |_| unreachable!()),
            Err(Error::ConfigurationInvalid)
        );
        assert_eq!(store.reconcile_priced_page_v1(2, |_| Ok(None)), Ok(0));
        let mut different = barrier.clone();
        for certificate in &mut different.prepares {
            certificate.body.expiry_height += 1;
        }
        assert_eq!(
            store.reconcile_priced_page_v1(2, |_| Ok(Some(different.clone()))),
            Ok(0)
        );
        let mut invalid = barrier.clone();
        crate::private_settlement::protocol::corrupt_quorum_signature_for_tests_v1(
            &mut invalid.prepares[0].quorum_signature,
            0,
        );
        assert_eq!(
            store.reconcile_priced_page_v1(2, |_| Ok(Some(invalid.clone()))),
            Err(Error::Corrupt)
        );
        for _ in 0..2 {
            assert_eq!(
                store.reconcile_priced_page_v1(1, |_| Ok(Some(barrier.clone()))),
                Ok(1)
            );
        }
        drop(store);
        let store = open();
        assert_eq!(store.reconcile_priced_page_v1(2, |_| unreachable!()), Ok(0));
        assert_eq!(store.prune(deadline), Ok(0));
        assert_eq!(store.prune(deadline + 1), Ok(2));
    }
}
