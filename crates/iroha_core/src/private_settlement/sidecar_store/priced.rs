//! Priced committee custody: the shared evidence object and the staged
//! result of a member's own priced leg.
//!
//! Before a member signs an availability share it stores the shared price
//! object and its own encrypted payment material. Prepare adds the verified
//! result. The store keeps three record kinds under
//! `.priced` in the store root, each a canonical Norito record with its own
//! magic and file extension:
//!
//! - the shared evidence object both committees received (`APW1`,
//!   `<address>.apw1`), addressed by its shared evidence digest and written
//!   once however many legs reference it;
//! - one local proof, encrypted capsule, policy, intent and commitment
//!   (`APL1`, `<key>.apl1`) per bundle and leg, including the common
//!   retention height and exact canonical lengths of both objects;
//! - the verified result of the member's own leg (`APQ1`, `<key>.apq1`),
//!   addressed by the digest of its `(bundle, ordinal)` key, so that a member
//!   never stages two different results for one leg.
//!
//! The shared object is written first. A crash between the two writes leaves
//! an unreferenced shared object and no staged leg, so no vote was signed; a
//! staged leg whose shared object is missing refuses the store at open. Both
//! writes go through the store's writer lock, staging namespace and atomic
//! create-new publication, and the store stays poisoned if either fails.
//!
//! A new shared object must fit the store's new-record envelope
//! ([`PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1`], 11 MiB): an
//! APX1 wire of at most `PRIVATE_SWAP_MAX_PROOF_BYTES_V1` (8 MiB) and both
//! leg statements do. Ordinary and priced custody share one record count and
//! byte total: both admission paths apply the store's single capacity check,
//! which counts the ordinary records, the uploads admitted but not yet
//! written, the priced records and the growth reserve of every live or
//! pending ordinary record. Every pending or retained leg reserves one
//! staged record until it is staged or pruned.
//!
//! Staged legs of both kinds hold nullifiers and output
//! commitments against each other within a note pool. A priced leg is refused
//! while a live priced leg (not past its expiry) or a staged ordinary leg
//! holds one of its keys; an ordinary leg is refused while a priced leg that
//! has not expired at the staging height holds one of its keys. Both indexes
//! are rebuilt at open, so the checks hold across a restart.
//!
//! Independent inventory slots pin the complete APL1 and APQ1 bytes across
//! reopen. The APL1 commitment includes the shared address and its deadline.
//! An operator can restore missing records from a trusted restricted source
//! through `PrivateSettlementFileSidecarStoreV1::repair_priced_custody_from_v1`.
//! Recovery never copies new obligations, shortens a deadline or signs a vote.

#[path = "priced_material.rs"]
mod material;
#[path = "priced_repair.rs"]
mod repair;
#[path = "retention.rs"]
mod retention;
use iroha_data_model::{
    account::AccountId,
    nexus::{
        PricedSettlementIntentV1, PrivateSettlementAuditCapsuleV1, PrivateSettlementAuditPolicyV1,
        private_settlement_proof_digest_v1, private_settlement_sidecar_material_bytes_len_v1,
        private_settlement_sidecar_material_digest_v1,
    },
};
use std::collections::BTreeMap;

use norito::codec::{Decode, Encode};

use super::inventory::PricedRecordV1;
use super::{
    Hash, PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1,
    PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1, PrivateDirectory,
    PrivateSettlementFileSidecarStoreV1, PrivateSettlementReservationKeysV1,
    PrivateSettlementSidecarStoreErrorV1 as Error, PublishMode, SIDECAR_RECORD_EXTENSION_V1,
    SidecarStoreStateV1, SidecarUsageV1, check_sponsor_capacity_v1, ensure_healthy_v1,
    ensure_reservations_available_v1, ensure_store_capacity_v1, parse_sidecar_file_name_v1,
    read_private_journal_bytes_v1, sidecar_file_name_v1, validate_sidecar_target_v1,
    validate_sidecar_writer_v1,
};
use crate::{
    private_settlement::state::ValidatedPrivateSettlementLegV1,
    private_swap::{
        availability::{PricedAvailabilityBodyV1, PricedAvailabilityRequestV1},
        committee::{PricedLocalLegV1, PricedSharedEvidenceV1, PricedVerifiedLegV1},
    },
};

/// Root child holding every priced record.
pub(super) const PRICED_DIRECTORY_V1: &str = ".priced";
const PRICED_SHARED_EVIDENCE_MAGIC_V1: [u8; 4] = *b"APW1";
const PRICED_SHARED_EVIDENCE_EXTENSION_V1: &str = ".apw1";
const PRICED_LOCAL_MAGIC_V1: [u8; 4] = *b"APL1";
const PRICED_LOCAL_EXTENSION_V1: &str = ".apl1";
const PRICED_STAGED_PREPARE_MAGIC_V1: [u8; 4] = *b"APQ1";
const PRICED_STAGED_PREPARE_EXTENSION_V1: &str = ".apq1";
const PRICED_RECORD_VERSION_V1: u8 = 1;
const PRICED_STAGED_LEG_KEY_DOMAIN_V1: &[u8] =
    b"iroha:nexus:priced-private-settlement:committee-staged-leg:v1\0";
/// Maximum canonical bytes of one staged Prepare record; it holds one phase
/// body, three digests, two nullifiers and three commitments.
const PRICED_STAGED_PREPARE_MAX_BYTES_V1: u64 = 64 * 1024;
/// The same hard record count covers all three priced kinds.
const PRICED_MAX_NAMES_V1: usize = PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1;

#[derive(Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_core::private_settlement::sidecar_store::DurablePricedSharedEvidenceV1"
)]
struct DurablePricedSharedEvidenceV1 {
    magic: [u8; 4],
    version: u8,
    evidence: PricedSharedEvidenceV1,
}

#[derive(Clone, PartialEq, Eq, Decode, Encode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_core::private_settlement::sidecar_store::DurablePricedStagedPrepareV1"
)]
struct DurablePricedStagedPrepareV1 {
    magic: [u8; 4],
    version: u8,
    verified: PricedVerifiedLegV1,
    custody_digest: Hash,
    /// The registered Prepare body digest, zero until the signer observes it.
    certified_body: [u8; 32],
}

#[derive(Decode, Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_core::private_settlement::sidecar_store::DurablePricedLocalV1")]
struct DurablePricedLocalV1 {
    magic: [u8; 4],
    version: u8,
    body: PricedAvailabilityBodyV1,
    intent: PricedSettlementIntentV1,
    local: PricedLocalLegV1,
    capsule: PrivateSettlementAuditCapsuleV1,
    policy: PrivateSettlementAuditPolicyV1,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PricedLocalIndexV1 {
    body: PricedAvailabilityBodyV1,
    sponsor: AccountId,
    local_digest: Hash,
    file_digest: Hash,
    bytes: u64,
}

impl PricedLocalIndexV1 {
    /// Pin both promised lengths and the original retention height at Prepare.
    fn pin(&self) -> Result<Hash, Error> {
        Ok(Hash::new(
            norito::encode_canonical(&self.body).map_err(|_| Error::Corrupt)?,
        ))
    }
}

/// In-memory index of the priced records, rebuilt at open.
#[derive(Debug, Default)]
pub(super) struct PricedCustodyIndexV1 {
    /// `.priced`, once it exists.
    directory: Option<PrivateDirectory>,
    /// Staged legs by the digest of their `(bundle, ordinal)` key.
    staged: BTreeMap<Hash, PricedVerifiedLegV1>,
    /// Legs whose matching Prepare certificate was observed in committed State.
    registered: std::collections::BTreeSet<Hash>,
    /// Last staged key examined by the bounded registration worker.
    reconciliation_cursor: Option<Hash>,
    /// Local retention pins, keyed independently even if both routes share a member.
    held: BTreeMap<Hash, PricedLocalIndexV1>,
    /// Admissions currently verifying proofs, by the same leg key.
    pending: BTreeMap<Hash, material::PendingPricedV1>,
    /// Canonical bytes of every shared object by address.
    shared: BTreeMap<Hash, u64>,
    /// Canonical bytes of every priced record.
    canonical_bytes: u64,
}

impl PricedCustodyIndexV1 {
    /// Match every decoded obligation to exactly one independent inventory slot.
    pub(super) fn inventory_records_v1(&self) -> Result<BTreeMap<PricedRecordV1, Hash>, Error> {
        let mut records = BTreeMap::new();
        for (&key, held) in &self.held {
            records.insert(PricedRecordV1::Local(key), held.file_digest);
            if let Some(verified) = self.staged.get(&key) {
                let bytes = encode_priced_staged_record_v1(
                    verified,
                    held.pin()?,
                    self.registered.contains(&key),
                )?;
                records.insert(PricedRecordV1::Prepare(key), Hash::new(&bytes));
            }
        }
        Ok(records)
    }

    /// Records and canonical bytes of every priced record.
    pub(super) fn usage(&self) -> SidecarUsageV1 {
        SidecarUsageV1 {
            records: self.staged.len() + self.shared.len() + self.held.len(),
            bytes: self.canonical_bytes,
        }
    }

    /// Whether a staged priced leg whose Prepare body has not expired at
    /// `height` holds a nullifier or an output commitment of
    /// the ordinary leg `ordinary` in the same note pool.
    ///
    /// One pass over the staged priced legs under the store lock, without
    /// allocation; an index without staged legs answers at once.
    pub(super) fn holds_any_live_v1(
        &self,
        ordinary: &ValidatedPrivateSettlementLegV1,
        height: u64,
    ) -> bool {
        if self.staged.is_empty() {
            return false;
        }
        let route = ordinary.delta().route;
        let pool_id = ordinary.pool_id();
        let (nullifiers, output_commitments) =
            (ordinary.nullifiers(), ordinary.output_commitments());
        self.staged
            .values()
            .filter(|staged| staged.prepare_body().expiry_height >= height)
            .any(|staged| {
                let keys = staged.keys();
                (keys.route, keys.pool_id) == (route, pool_id)
                    && (keys
                        .nullifiers
                        .iter()
                        .any(|nullifier| nullifiers.contains(nullifier))
                        || keys
                            .output_commitments
                            .iter()
                            .any(|commitment| output_commitments.contains(commitment)))
            })
    }
}

/// The address of the staged result of leg `leg_ordinal` of `bundle_id`.
fn priced_staged_leg_key_v1(bundle_id: Hash, leg_ordinal: u8) -> Hash {
    let bundle: [u8; Hash::LENGTH] = bundle_id.into();
    Hash::new_from_chunks(&[PRICED_STAGED_LEG_KEY_DOMAIN_V1, &bundle, &[leg_ordinal]])
}

fn priced_file_name_v1(digest: Hash, extension: &str) -> String {
    let mut name = sidecar_file_name_v1(digest);
    name.truncate(name.len() - SIDECAR_RECORD_EXTENSION_V1.len());
    name.push_str(extension);
    name
}

fn parse_priced_file_name_v1(name: &str, extension: &str) -> Result<Hash, Error> {
    let stem = name.strip_suffix(extension).ok_or(Error::Corrupt)?;
    let digest = parse_sidecar_file_name_v1(&format!("{stem}{SIDECAR_RECORD_EXTENSION_V1}"))?;
    if priced_file_name_v1(digest, extension) != name {
        return Err(Error::Corrupt);
    }
    Ok(digest)
}

/// The canonical record of one shared object, refused beyond the new-record
/// envelope.
fn encode_priced_shared_record_v1(evidence: &PricedSharedEvidenceV1) -> Result<Vec<u8>, Error> {
    let bytes = norito::encode_canonical(&DurablePricedSharedEvidenceV1 {
        magic: PRICED_SHARED_EVIDENCE_MAGIC_V1,
        version: PRICED_RECORD_VERSION_V1,
        evidence: evidence.clone(),
    })
    .map_err(|_| Error::InvalidSidecar)?;
    if bytes.len() as u64 > PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1 {
        return Err(Error::CapacityExceeded);
    }
    Ok(bytes)
}

fn encode_priced_staged_record_v1(
    verified: &PricedVerifiedLegV1,
    custody_digest: Hash,
    registered: bool,
) -> Result<Vec<u8>, Error> {
    let bytes = norito::encode_canonical(&DurablePricedStagedPrepareV1 {
        magic: PRICED_STAGED_PREPARE_MAGIC_V1,
        version: PRICED_RECORD_VERSION_V1,
        verified: verified.clone(),
        custody_digest,
        certified_body: if registered {
            verified
                .prepare_body()
                .digest()
                .map_err(|_| Error::Corrupt)?
                .into()
        } else {
            [0; 32]
        },
    })
    .map_err(|_| Error::InvalidSidecar)?;
    if bytes.len() as u64 > PRICED_STAGED_PREPARE_MAX_BYTES_V1 {
        return Err(Error::CapacityExceeded);
    }
    Ok(bytes)
}

/// The ordinary reservation keys a priced leg would take.
fn priced_reservation_keys_v1(
    verified: &PricedVerifiedLegV1,
) -> PrivateSettlementReservationKeysV1 {
    let keys = verified.keys();
    PrivateSettlementReservationKeysV1 {
        nullifiers: keys
            .nullifiers
            .iter()
            .map(|nullifier| (keys.route, keys.pool_id, *nullifier))
            .collect(),
        output_commitments: keys
            .output_commitments
            .iter()
            .map(|commitment| (keys.route, keys.pool_id, *commitment))
            .collect(),
    }
}

/// Load and check every priced record at open.
///
/// A record with another name, magic or version, a non-canonical or
/// malformed record, a record whose name is not its address, and a staged
/// leg whose shared object is missing all refuse the store.
pub(super) fn load_priced_custody_v1(
    root: &PrivateDirectory,
    state: &mut SidecarStoreStateV1,
) -> Result<(), Error> {
    let Some(directory) = root
        .open_child_optional(PRICED_DIRECTORY_V1)
        .map_err(|_| Error::Corrupt)?
    else {
        return Ok(());
    };
    // Persist the namespace before resolving any interrupted inventory intent.
    directory.sync().map_err(|_| Error::Backend)?;
    let names = directory
        .entries(PRICED_MAX_NAMES_V1)
        .map_err(|_| Error::Corrupt)?;
    let mut index = PricedCustodyIndexV1::default();
    let mut pins = BTreeMap::new();
    for name in names {
        let name = name.into_string().map_err(|_| Error::Corrupt)?;
        let length = if name.ends_with(PRICED_SHARED_EVIDENCE_EXTENSION_V1) {
            let address = parse_priced_file_name_v1(&name, PRICED_SHARED_EVIDENCE_EXTENSION_V1)?;
            let bytes = read_private_journal_bytes_v1(
                &directory,
                &name,
                PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1,
            )?;
            let record = norito::decode_canonical::<DurablePricedSharedEvidenceV1>(&bytes)
                .map_err(|_| Error::Corrupt)?;
            if record.magic != PRICED_SHARED_EVIDENCE_MAGIC_V1
                || record.version != PRICED_RECORD_VERSION_V1
                || record.evidence.digest().map_err(|_| Error::Corrupt)? != address
            {
                return Err(Error::Corrupt);
            }
            let length = bytes.len() as u64;
            index.shared.insert(address, length);
            length
        } else if name.ends_with(PRICED_LOCAL_EXTENSION_V1) {
            let key = parse_priced_file_name_v1(&name, PRICED_LOCAL_EXTENSION_V1)?;
            let held = material::read_priced_local_v1(&directory, key)?;
            let bytes = held.bytes;
            index.held.insert(key, held);
            bytes
        } else {
            let key = parse_priced_file_name_v1(&name, PRICED_STAGED_PREPARE_EXTENSION_V1)?;
            let bytes = read_private_journal_bytes_v1(
                &directory,
                &name,
                PRICED_STAGED_PREPARE_MAX_BYTES_V1,
            )?;
            let record = norito::decode_canonical::<DurablePricedStagedPrepareV1>(&bytes)
                .map_err(|_| Error::Corrupt)?;
            let verified = record.verified;
            if record.magic != PRICED_STAGED_PREPARE_MAGIC_V1
                || record.version != PRICED_RECORD_VERSION_V1
                || !verified.is_well_formed()
                || priced_staged_leg_key_v1(verified.bundle_id().0, verified.leg_ordinal()) != key
            {
                return Err(Error::Corrupt);
            }
            if record.certified_body != [0; 32] {
                let expected: [u8; 32] = verified
                    .prepare_body()
                    .digest()
                    .map_err(|_| Error::Corrupt)?
                    .into();
                if expected != record.certified_body {
                    return Err(Error::Corrupt);
                }
                index.registered.insert(key);
            }
            pins.insert(key, record.custody_digest);
            index.staged.insert(key, verified);
            bytes.len() as u64
        };
        index.canonical_bytes = index
            .canonical_bytes
            .checked_add(length)
            .ok_or(Error::CapacityExceeded)?;
    }
    if index.staged.iter().any(|(key, verified)| {
        !index.held.contains_key(key)
            || !index
                .shared
                .contains_key(&verified.shared_evidence_digest())
    }) {
        return Err(Error::Corrupt);
    }
    if state.index.len() + state.provisional_index.len() + index.reserved_usage()?.records
        > PRIVATE_SETTLEMENT_SIDECAR_HARD_MAX_RECORDS_V1
    {
        return Err(Error::CapacityExceeded);
    }
    for (key, held) in &index.held {
        let address = held.body.shared_evidence_digest;
        let shared = *index.shared.get(&address).ok_or(Error::Corrupt)?;
        if let Some(pin) = pins.get(key)
            && *pin != held.pin()?
        {
            return Err(Error::Corrupt);
        }
        if index.staged.get(key).is_some_and(|staged| {
            staged.local_leg_digest() != held.local_digest
                || staged.shared_evidence_digest() != address
        }) {
            return Err(Error::Corrupt);
        }
        state.accounting.charge(
            &held.sponsor,
            !index.registered.contains(key),
            false,
            held.charge_bytes(shared)?,
        )?;
    }
    index.directory = Some(directory);
    state.priced = index;
    Ok(())
}

impl PrivateSettlementFileSidecarStoreV1 {
    /// Durably stage one verified priced leg against its retained pair.
    ///
    /// An exact retry of the staged result writes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Conflict`] when another result is staged for the leg
    /// or a live priced leg or a staged ordinary leg holds one of its keys,
    /// [`Error::CapacityExceeded`] beyond the record envelope,
    /// [`Error::InvalidTransition`] without custody, [`Error::InvalidSidecar`] for evidence
    /// that is not the leg's, and a storage error otherwise.
    pub(crate) fn stage_priced_prepare_v1(
        &self,
        shared: &PricedSharedEvidenceV1,
        verified: &PricedVerifiedLegV1,
    ) -> Result<(), Error> {
        if !verified.is_well_formed() {
            return Err(Error::InvalidTransition);
        }
        let address = shared.digest().map_err(|_| Error::InvalidSidecar)?;
        if address != verified.shared_evidence_digest() {
            return Err(Error::InvalidSidecar);
        }

        let key = priced_staged_leg_key_v1(verified.bundle_id().0, verified.leg_ordinal());

        let mut guard = self.state.lock().map_err(|_| Error::Backend)?;
        let state = &mut *guard;
        ensure_healthy_v1(state)?;
        if let Some(existing) = state.priced.staged.get(&key) {
            return if existing.same_result_as(verified) {
                Ok(())
            } else {
                Err(Error::Conflict)
            };
        }
        ensure_reservations_available_v1(state, key, Some(&priced_reservation_keys_v1(verified)))?;
        let height = verified.verified_at_height();
        if state.priced.staged.values().any(|other| {
            other.prepare_body().expiry_height >= height && other.overlaps(verified.keys())
        }) {
            return Err(Error::Conflict);
        }
        // Admission already held a slot and the maximum APQ1 size for this leg.
        // Consume it even if the operator reduced the quota after certification.
        let held = state
            .priced
            .held
            .get(&key)
            .ok_or(Error::InvalidTransition)?;
        if held.body.shared_evidence_digest != address
            || held.local_digest != verified.local_leg_digest()
            || !state.priced.shared.contains_key(&address)
        {
            return Err(Error::Conflict);
        }
        state.inventory.check_priced(
            &self.inventory_directory,
            PricedRecordV1::Local(key),
            held.file_digest,
        )?;
        state.inventory.ensure_slot_available()?;
        let staged_bytes = encode_priced_staged_record_v1(verified, held.pin()?, false)?;
        Self::commit_transition_v1(state, |state| {
            let directory = state.priced.directory.as_ref().ok_or(Error::Corrupt)?;
            state.poisoned = true;
            state.inventory.change_priced(
                self,
                PricedRecordV1::Prepare(key),
                None,
                Some(Hash::new(&staged_bytes)),
                || {
                    self.persist_priced_record_v1(
                        directory,
                        &priced_file_name_v1(key, PRICED_STAGED_PREPARE_EXTENSION_V1),
                        &staged_bytes,
                    )
                },
            )?;
            state.priced.staged.insert(key, verified.clone());
            state.priced.canonical_bytes += staged_bytes.len() as u64;
            state.poisoned = false;
            Ok(())
        })
    }

    /// The staged result of leg `leg_ordinal` of `bundle_id`, if any.
    ///
    /// Recheck the durable bytes against the open store's index before Commit.
    ///
    /// # Errors
    ///
    /// Returns a storage error when poisoned or if the staged record changed.
    pub(crate) fn staged_priced_prepare_v1(
        &self,
        bundle_id: Hash,
        leg_ordinal: u8,
    ) -> Result<Option<PricedVerifiedLegV1>, Error> {
        let state = self.state.lock().map_err(|_| Error::Backend)?;
        ensure_healthy_v1(&state)?;
        let key = priced_staged_leg_key_v1(bundle_id, leg_ordinal);
        let Some(verified) = state.priced.staged.get(&key) else {
            return Ok(None);
        };
        let directory = state.priced.directory.as_ref().ok_or(Error::Corrupt)?;
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
        let bytes = read_private_journal_bytes_v1(
            directory,
            &priced_file_name_v1(key, PRICED_STAGED_PREPARE_EXTENSION_V1),
            PRICED_STAGED_PREPARE_MAX_BYTES_V1,
        )?;
        state.inventory.check_priced(
            &self.inventory_directory,
            PricedRecordV1::Prepare(key),
            Hash::new(bytes.as_slice()),
        )?;
        let pin = state.priced.held.get(&key).ok_or(Error::Corrupt)?.pin()?;
        if bytes.as_slice()
            != encode_priced_staged_record_v1(
                verified,
                pin,
                state.priced.registered.contains(&key),
            )?
            .as_slice()
        {
            return Err(Error::Corrupt);
        }
        Ok(Some(verified.clone()))
    }

    /// The shared evidence object at `address`, if this store holds it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Corrupt`] for a record that no longer matches its
    /// address, and a storage error otherwise.
    pub(crate) fn priced_shared_evidence_v1(
        &self,
        address: Hash,
    ) -> Result<Option<PricedSharedEvidenceV1>, Error> {
        let state = self.state.lock().map_err(|_| Error::Backend)?;
        ensure_healthy_v1(&state)?;
        if !state.priced.shared.contains_key(&address) {
            return Ok(None);
        }
        let directory = state.priced.directory.as_ref().ok_or(Error::Corrupt)?;
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
        let bytes = read_private_journal_bytes_v1(
            directory,
            &priced_file_name_v1(address, PRICED_SHARED_EVIDENCE_EXTENSION_V1),
            PRIVATE_SETTLEMENT_SIDECAR_MAX_ADMITTED_RECORD_BYTES_V1,
        )?;
        // The complete snapshot is owned. Its digest must still match the
        // exact address pinned by the retained local record.
        drop(state);
        let record = norito::decode_canonical::<DurablePricedSharedEvidenceV1>(&bytes)
            .map_err(|_| Error::Corrupt)?;
        if record.magic != PRICED_SHARED_EVIDENCE_MAGIC_V1
            || record.version != PRICED_RECORD_VERSION_V1
            || record.evidence.digest().map_err(|_| Error::Corrupt)? != address
        {
            return Err(Error::Corrupt);
        }
        Ok(Some(record.evidence))
    }

    fn persist_priced_record_v1(
        &self,
        directory: &PrivateDirectory,
        name: &str,
        bytes: &[u8],
    ) -> Result<(), Error> {
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)?;
        validate_sidecar_target_v1(directory, name, false)?;
        directory
            .write_atomic_from_staging(&self.staging, name, bytes, PublishMode::CreateNew)
            .map_err(|_| Error::Backend)?;
        validate_sidecar_writer_v1(&self.staging, &self.writer_lock)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    //! Bounds and file names of the priced records.

    use super::*;

    /// The canonical length of the shared record of `evidence`.
    pub(crate) fn priced_shared_record_len_v1(evidence: &PricedSharedEvidenceV1) -> usize {
        norito::encode_canonical(&DurablePricedSharedEvidenceV1 {
            magic: PRICED_SHARED_EVIDENCE_MAGIC_V1,
            version: PRICED_RECORD_VERSION_V1,
            evidence: evidence.clone(),
        })
        .expect("encode the shared record")
        .len()
    }

    /// The canonical length of the staged record of `verified`.
    pub(crate) fn priced_staged_record_len_v1(verified: &PricedVerifiedLegV1) -> usize {
        encode_priced_staged_record_v1(verified, Hash::new(b"custody pin size"), false)
            .expect("encode the staged record")
            .len()
    }

    /// Measure the actual local file independently of the admission counters.
    /// Before staging, the store must also hold a full Prepare slot.
    pub(crate) fn priced_local_and_reserve_bytes_v1(
        root: &std::path::Path,
        verified: &PricedVerifiedLegV1,
    ) -> (u64, u64) {
        let key = priced_staged_leg_key_v1(verified.bundle_id().0, verified.leg_ordinal());
        let file = root
            .join(PRICED_DIRECTORY_V1)
            .join(priced_file_name_v1(key, PRICED_LOCAL_EXTENSION_V1));
        let bytes = std::fs::metadata(file).expect("retained payment").len();
        (bytes, PRICED_STAGED_PREPARE_MAX_BYTES_V1)
    }

    /// Whether the store's envelope admits the shared record of `evidence`.
    pub(crate) fn priced_shared_record_admitted_v1(
        evidence: &PricedSharedEvidenceV1,
    ) -> Result<(), Error> {
        encode_priced_shared_record_v1(evidence).map(|_| ())
    }

    #[test]
    fn priced_record_names_round_trip_and_refuse_other_extensions() {
        let digest = Hash::new(b"priced record name");
        for extension in [
            PRICED_SHARED_EVIDENCE_EXTENSION_V1,
            PRICED_LOCAL_EXTENSION_V1,
            PRICED_STAGED_PREPARE_EXTENSION_V1,
        ] {
            let name = priced_file_name_v1(digest, extension);
            assert_eq!(name.len(), 64 + extension.len());
            assert_eq!(parse_priced_file_name_v1(&name, extension), Ok(digest));
            assert_eq!(
                parse_priced_file_name_v1(&name.to_uppercase(), extension),
                Err(Error::Corrupt)
            );
        }
        let shared = priced_file_name_v1(digest, PRICED_SHARED_EVIDENCE_EXTENSION_V1);
        assert_eq!(
            parse_priced_file_name_v1(&shared, PRICED_STAGED_PREPARE_EXTENSION_V1),
            Err(Error::Corrupt)
        );
        assert_ne!(
            priced_staged_leg_key_v1(digest, 0),
            priced_staged_leg_key_v1(digest, 1)
        );
    }
}
