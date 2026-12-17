//! Durable local custody of one priced leg. The index holds commitments only.
//! Before any share or vote, read the actual files while holding the writer lease.

use super::*;

impl DurablePricedLocalV1 {
    fn index(&self, key: Hash, bytes: &[u8]) -> Result<PricedLocalIndexV1, Error> {
        let invalid = Error::Corrupt;
        let body = &self.body.local;
        let leg = &self.local;
        let statement = &leg.statement;
        let aad = &self.capsule.aad;
        self.intent.validate().map_err(|_| invalid)?;
        body.validate_shape().map_err(|_| invalid)?;
        self.capsule
            .validate_against(&self.policy)
            .map_err(|_| invalid)?;
        leg.delta.validate_against(statement).map_err(|_| invalid)?;
        #[expect(
            clippy::suspicious_operation_groupings,
            reason = "the capsule's plaintext_commitment binds the statement's audit_plaintext_commitment"
        )]
        if self.magic != PRICED_LOCAL_MAGIC_V1
            || self.version != PRICED_RECORD_VERSION_V1
            || priced_staged_leg_key_v1(body.bundle_id, body.leg_ordinal) != key
            || body.bundle_id != self.intent.bundle_id.0
            || statement.expiry_height != self.intent.material.expiry_height
            || body.network_id != self.intent.material.network_id
            || body.authority_context_height != self.intent.material.authority_context_height
            || statement.account_funding.is_some()
            || body.bundle_id != statement.bundle_id
            || body.leg_ordinal != statement.leg_ordinal
            || body.route != statement.route
            || body.network_id != statement.network_id
            || body.authority_context_height != statement.authority_context_height
            // The exact governed horizon was pinned at admission. Reopening
            // cannot substitute the current policy for the original promise.
            || body.retention_until_height <= statement.expiry_height
            || body.authority_digest != aad.authority_digest
            || body.route != aad.route
            || body.authority_context_height != aad.authority_context_height
            || body.network_id != aad.network_id
            || body.bundle_id != aad.bundle_id
            || body.leg_ordinal != aad.leg_ordinal
            || aad.audit_policy_digest != statement.audit_policy_digest
            || aad.audit_key_epoch != statement.audit_key_epoch
            || aad.plaintext_commitment != statement.audit_plaintext_commitment
            || self.capsule.digest().map_err(|_| invalid)? != statement.audit_capsule_digest
            || leg.delta.proof_digest != private_settlement_proof_digest_v1(&leg.apz_proof)
            || body.payload_digest
                != private_settlement_sidecar_material_digest_v1(
                    statement,
                    &leg.apz_proof,
                    &leg.delta,
                    &self.capsule,
                )
                .map_err(|_| invalid)?
            || usize::try_from(body.payload_bytes).ok()
                != Some(
                    private_settlement_sidecar_material_bytes_len_v1(
                        statement,
                        &leg.apz_proof,
                        &leg.delta,
                        &self.capsule,
                    )
                    .map_err(|_| invalid)?,
                )
        {
            return Err(invalid);
        }
        Ok(PricedLocalIndexV1 {
            body: self.body,
            sponsor: self.intent.material.sponsor().clone(),
            local_digest: leg.digest().map_err(|_| invalid)?,
            file_digest: Hash::new(bytes),
            bytes: bytes.len() as u64,
        })
    }
}

fn read_priced_local_bytes_v1(
    directory: &PrivateDirectory,
    key: Hash,
) -> Result<zeroize::Zeroizing<Vec<u8>>, Error> {
    read_private_journal_bytes_v1(
        directory,
        &priced_file_name_v1(key, PRICED_LOCAL_EXTENSION_V1),
        PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1,
    )
}

fn decode_priced_local_v1(
    key: Hash,
    bytes: &[u8],
) -> Result<(DurablePricedLocalV1, PricedLocalIndexV1), Error> {
    let record =
        norito::decode_canonical::<DurablePricedLocalV1>(bytes).map_err(|_| Error::Corrupt)?;
    let index = record.index(key, bytes)?;
    Ok((record, index))
}

pub(super) fn read_priced_local_v1(
    directory: &PrivateDirectory,
    key: Hash,
) -> Result<PricedLocalIndexV1, Error> {
    let bytes = read_priced_local_bytes_v1(directory, key)?;
    Ok(decode_priced_local_v1(key, &bytes)?.1)
}

impl PricedLocalIndexV1 {
    /// Charge the full shared record to each independent promise, even when
    /// only one copy is present on disk. Global accounting counts that copy once.
    pub(super) fn charge_bytes(&self, shared: u64) -> Result<u64, Error> {
        self.bytes
            .checked_add(shared)
            .ok_or(Error::CapacityExceeded)
    }
}

/// A new leg occupies its quota while the expensive proof checks run.
#[derive(Debug)]
pub(super) struct PendingPricedV1 {
    sponsor: AccountId,
    charge: u64,
    added: SidecarUsageV1,
}

impl PricedCustodyIndexV1 {
    pub(in crate::private_settlement::sidecar_store) fn pending_for(
        &self,
        sponsor: &AccountId,
    ) -> Result<SidecarUsageV1, Error> {
        self.pending
            .values()
            .filter(|p| &p.sponsor == sponsor)
            .try_fold(SidecarUsageV1::default(), |sum, p| {
                sum.plus(SidecarUsageV1 {
                    records: 1,
                    bytes: p.charge,
                })
                .ok_or(Error::CapacityExceeded)
            })
    }

    pub(in crate::private_settlement::sidecar_store) fn reserved_usage(
        &self,
    ) -> Result<SidecarUsageV1, Error> {
        let slots = self
            .held
            .len()
            .checked_sub(self.staged.len())
            .ok_or(Error::Corrupt)?;
        let held = self
            .usage()
            .plus(SidecarUsageV1 {
                records: slots,
                bytes: (slots as u64)
                    .checked_mul(PRICED_STAGED_PREPARE_MAX_BYTES_V1)
                    .ok_or(Error::CapacityExceeded)?,
            })
            .ok_or(Error::CapacityExceeded)?;
        self.pending.values().try_fold(held, |sum, p| {
            sum.plus(p.added).ok_or(Error::CapacityExceeded)
        })
    }
}

/// Owns the single pending entry for this leg. No proof work holds the mutex.
#[must_use]
pub(crate) struct PricedMaterialAdmissionV1<'a> {
    store: &'a PrivateSettlementFileSidecarStoreV1,
    key: Hash,
    held: PricedLocalIndexV1,
    bytes: Vec<u8>,
    shared: Vec<u8>,
    reserved: bool,
}

impl Drop for PricedMaterialAdmissionV1<'_> {
    fn drop(&mut self) {
        if self.reserved
            && let Ok(mut state) = self.store.state.lock()
        {
            state.priced.pending.remove(&self.key);
        }
    }
}

impl PricedMaterialAdmissionV1<'_> {
    /// Take over the reservation or reread both files on an exact retry.
    pub(crate) fn persist(mut self) -> Result<(), Error> {
        let store = self.store;
        let key = self.key;
        let held = &self.held;
        let address = held.body.shared_evidence_digest;
        let mut guard = store.state.lock().map_err(|_| Error::Backend)?;
        ensure_healthy_v1(&guard)?;
        validate_sidecar_writer_v1(&store.staging, &store.writer_lock)?;
        // Both records and their inventory pin reach the disk before the caller signs.
        PrivateSettlementFileSidecarStoreV1::commit_transition_v1(&mut guard, |state| {
            let new_shared = !state.priced.shared.contains_key(&address);
            if !new_shared {
                let directory = state.priced.directory.as_ref().ok_or(Error::Corrupt)?;
                let on_disk = read_private_journal_bytes_v1(
                    directory,
                    &priced_file_name_v1(address, PRICED_SHARED_EVIDENCE_EXTENSION_V1),
                    PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1,
                )?;
                if on_disk.as_slice() != self.shared.as_slice() {
                    return Err(Error::Corrupt);
                }
            }
            if !self.reserved {
                if new_shared || state.priced.held.get(&key) != Some(held) {
                    return Err(Error::Conflict);
                }
                let directory = state.priced.directory.as_ref().ok_or(Error::Corrupt)?;
                state.inventory.check_priced(
                    &store.inventory_directory,
                    PricedRecordV1::Local(key),
                    held.file_digest,
                )?;
                return if &read_priced_local_v1(directory, key)? == held {
                    Ok(())
                } else {
                    Err(Error::Corrupt)
                };
            }
            let pending = state.priced.pending.remove(&key).ok_or(Error::Corrupt)?;
            self.reserved = false;
            let added = if new_shared {
                pending.charge
            } else {
                held.bytes
            };
            if state.priced.held.contains_key(&key) || added > pending.added.bytes {
                return Err(Error::Conflict);
            }
            state.inventory.ensure_slot_available()?;
            state.poisoned = true;
            if state.priced.directory.is_none() {
                state.priced.directory = Some(
                    store
                        .root
                        .create_child(PRICED_DIRECTORY_V1)
                        .map_err(|_| Error::Backend)?,
                );
                store.root.sync().map_err(|_| Error::Backend)?;
            }
            let directory = state.priced.directory.as_ref().ok_or(Error::Backend)?;
            if new_shared {
                store.persist_priced_record_v1(
                    directory,
                    &priced_file_name_v1(address, PRICED_SHARED_EVIDENCE_EXTENSION_V1),
                    &self.shared,
                )?;
                state
                    .priced
                    .shared
                    .insert(address, self.shared.len() as u64);
            }
            state.inventory.change_priced(
                store,
                PricedRecordV1::Local(key),
                None,
                Some(held.file_digest),
                || {
                    store.persist_priced_record_v1(
                        directory,
                        &priced_file_name_v1(key, PRICED_LOCAL_EXTENSION_V1),
                        &self.bytes,
                    )
                },
            )?;
            state
                .accounting
                .charge(&held.sponsor, true, false, pending.charge)?;
            state.priced.canonical_bytes += added;
            state.priced.held.insert(key, self.held.clone());
            state.poisoned = false;
            Ok(())
        })
    }
}

impl PrivateSettlementFileSidecarStoreV1 {
    /// Reserve sponsor quota, both objects and the later staged record.
    pub(crate) fn admit_priced_material_v1(
        &self,
        upload: &PricedAvailabilityRequestV1<'_>,
        body: PricedAvailabilityBodyV1,
    ) -> Result<PricedMaterialAdmissionV1<'_>, Error> {
        let record = DurablePricedLocalV1 {
            magic: PRICED_LOCAL_MAGIC_V1,
            version: PRICED_RECORD_VERSION_V1,
            body,
            intent: upload.intent.clone(),
            local: upload.local.clone(),
            capsule: upload.capsule.clone(),
            policy: upload.policy.clone(),
        };
        let key = priced_staged_leg_key_v1(body.local.bundle_id, body.local.leg_ordinal);
        let bytes = norito::encode_canonical(&record).map_err(|_| Error::InvalidSidecar)?;
        if bytes.len() as u64 > PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1 {
            return Err(Error::CapacityExceeded);
        }
        let held = record.index(key, &bytes)?;
        let address = body.shared_evidence_digest;
        let shared = encode_priced_shared_record_v1(upload.shared)?;
        let mut guard = self.state.lock().map_err(|_| Error::Backend)?;
        let state = &mut *guard;
        ensure_healthy_v1(state)?;
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
        let reserved = if let Some(previous) = state.priced.held.get(&key) {
            if previous != &held {
                return Err(Error::Conflict);
            }
            false
        } else {
            state.inventory.ensure_slot_available()?;
            if state.priced.pending.contains_key(&key) {
                return Err(Error::AdmissionPending);
            }
            let new_shared = !state.priced.shared.contains_key(&address);
            let charge = held.charge_bytes(shared.len() as u64)?;
            let pending = check_sponsor_capacity_v1(
                state,
                self.config,
                &held.sponsor,
                SidecarUsageV1 {
                    records: 1,
                    bytes: charge,
                },
            )?;
            let added = SidecarUsageV1 {
                records: 2 + usize::from(new_shared),
                bytes: (if new_shared { charge } else { held.bytes })
                    .checked_add(PRICED_STAGED_PREPARE_MAX_BYTES_V1)
                    .ok_or(Error::CapacityExceeded)?,
            };
            ensure_store_capacity_v1(state, self.config, pending, added, 0)?;
            state.priced.pending.insert(
                key,
                PendingPricedV1 {
                    sponsor: held.sponsor.clone(),
                    charge,
                    added,
                },
            );
            true
        };
        Ok(PricedMaterialAdmissionV1 {
            store: self,
            key,
            held,
            bytes,
            shared,
            reserved,
        })
    }

    #[cfg(test)]
    pub(crate) fn retain_priced_material_v1(
        &self,
        upload: &PricedAvailabilityRequestV1<'_>,
        body: PricedAvailabilityBodyV1,
    ) -> Result<(), Error> {
        self.admit_priced_material_v1(upload, body)?.persist()
    }

    /// Snapshot the file and its inventory pin together. Decode the owned bytes
    /// outside the mutex so unrelated payments can acquire the writer.
    fn pinned_priced_local_v1(
        &self,
        bundle: Hash,
        ordinal: u8,
        expected: Option<&PricedAvailabilityBodyV1>,
    ) -> Result<(DurablePricedLocalV1, Hash), Error> {
        let state = self.state.lock().map_err(|_| Error::Backend)?;
        ensure_healthy_v1(&state)?;
        let key = priced_staged_leg_key_v1(bundle, ordinal);
        let pinned = state
            .priced
            .held
            .get(&key)
            .ok_or(Error::InvalidTransition)?;
        if expected.is_some_and(|body| body != &pinned.body) {
            return Err(Error::Conflict);
        }
        let directory = state.priced.directory.as_ref().ok_or(Error::Corrupt)?;
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
        state.inventory.check_priced(
            &self.inventory_directory,
            PricedRecordV1::Local(key),
            pinned.file_digest,
        )?;
        let bytes = read_priced_local_bytes_v1(directory, key)?;
        let pinned = pinned.clone();
        drop(state);
        let (record, index) = decode_priced_local_v1(key, &bytes)?;
        if index != pinned {
            return Err(Error::Corrupt);
        }
        Ok((record, index.local_digest))
    }

    /// Return the retained leg for the exact certified intent. No caller
    /// controls the policy, capsule or proof bytes used by Prepare.
    pub(in crate::private_settlement) fn priced_local_for_prepare_v1(
        &self,
        intent: &PricedSettlementIntentV1,
        expected: &PricedAvailabilityBodyV1,
    ) -> Result<
        (
            PricedLocalLegV1,
            PrivateSettlementAuditCapsuleV1,
            PrivateSettlementAuditPolicyV1,
        ),
        Error,
    > {
        let (record, _) = self.pinned_priced_local_v1(
            intent.bundle_id.0,
            expected.local.leg_ordinal,
            Some(expected),
        )?;
        if &record.intent != intent {
            return Err(Error::Conflict);
        }
        Ok((record.local, record.capsule, record.policy))
    }

    /// Match the exact local leg to the immutable pin rebuilt at store open.
    /// The shared object is read separately by its certified address.
    pub(crate) fn priced_material_v1(
        &self,
        bundle: Hash,
        ordinal: u8,
    ) -> Result<(PricedAvailabilityBodyV1, Hash), Error> {
        let (record, digest) = self.pinned_priced_local_v1(bundle, ordinal, None)?;
        Ok((record.body, digest))
    }
}
