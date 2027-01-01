//! Transactional capture of FASTPQ transcript execution context.
//!
//! These records preserve local execution provenance only. They are not finality
//! proofs, qualified compact statements or spend-authority tokens.

#[cfg(test)]
use std::collections::BTreeSet;
use std::{
    collections::BTreeMap,
    sync::{Arc, OnceLock, Weak},
};

use crate::state::FastpqSourceInventoryV1;
use iroha_crypto::Hash;
use iroha_data_model::fastpq::{
    FastpqSourceExecutionKindV1, FastpqSourceLaneV1, FastpqSourceStatementContextV1,
};
use iroha_model_base::{topology::DataSpaceId, topology::LaneId};
use thiserror::Error;

pub use iroha_data_model::fastpq::FastpqSourceRouteV1 as FastpqCapturedSourceRoute;

/// Captured local context for one finalized transcript-map key.
///
/// Only execution can construct this record. It still provides no consensus
/// finality or remote authority. Complete entry inventory and statement binding
/// must be established separately before creating a source-manifest attestation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FastpqCapturedTranscriptSource {
    source: FastpqSourceStatementContextV1,
    entry_hash: Hash,
    route: FastpqCapturedSourceRoute,
    dataspace_id: DataSpaceId,
    first_fragment_index: u64,
    execution_kind: FastpqSourceExecutionKindV1,
}

impl FastpqCapturedTranscriptSource {
    /// Network and height of the local execution scope.
    pub const fn source(&self) -> FastpqSourceStatementContextV1 {
        self.source
    }
    /// Exact key used by the finalized transcript accumulator.
    pub const fn entry_hash(&self) -> Hash {
        self.entry_hash
    }
    /// Captured runtime route, with an explicit absence of lane context.
    pub const fn route(&self) -> FastpqCapturedSourceRoute {
        self.route
    }
    /// Effective runtime dataspace, including the normal universal default.
    pub const fn dataspace_id(&self) -> DataSpaceId {
        self.dataspace_id
    }
    /// First applied state-fragment index which contributed to this transcript key.
    /// Batched calls may share this index; it is not a complete source-entry order.
    pub const fn first_fragment_index(&self) -> u64 {
        self.first_fragment_index
    }
    /// Whether the key came from typed native protocol purpose rather than an execution call.
    pub const fn is_protocol_purpose(&self) -> bool {
        matches!(
            self.execution_kind,
            FastpqSourceExecutionKindV1::ProtocolPurpose
        )
    }
    /// Exact execution kind retained for canonical source-statement construction.
    pub const fn execution_kind(&self) -> FastpqSourceExecutionKindV1 {
        self.execution_kind
    }
}

/// Failure while retaining the local source context of a transfer transcript.
/// Errors remain latched for the block scope; callers never receive a partial map.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum FastpqSourceCaptureError {
    /// An explicit runtime lane has no active incarnation at the source height.
    #[error(
        "FASTPQ source lane {lane_id} for transcript {entry_hash} has no frozen active incarnation"
    )]
    MissingLaneIncarnation {
        /// Explicit execution lane which failed resolution.
        lane_id: LaneId,
        /// Transcript key for which the source lane could not be resolved.
        entry_hash: Hash,
    },
    /// Transcript recording used a hash different from the active execution identity.
    #[error("FASTPQ transcript hash differs from its active execution call")]
    ExecutionIdentityMismatch,
    /// One transcript key was reused with conflicting source, route or identity kind.
    #[error("FASTPQ transcript key {entry_hash} has conflicting execution source context")]
    ConflictingSource {
        /// Conflicting transcript-map key.
        entry_hash: Hash,
    },
    /// A local execution-fragment index cannot fit the canonical scalar.
    #[error("FASTPQ source execution-fragment index exceeds u64")]
    FragmentIndexOutOfRange,
    /// Final source access was requested before the local capture boundary was sealed.
    #[error("FASTPQ source capture has not been sealed")]
    CaptureNotSealed,
    /// A healthy local capture boundary was already sealed and cannot be sealed again.
    #[error("FASTPQ source capture has already been sealed")]
    CaptureAlreadySealed,
    /// Transcript capture was applied after the local source inventory was sealed.
    #[error("FASTPQ transcript capture was applied after source sealing")]
    AppliedAfterSeal,
    /// Evidence extraction selected a transcript without an applied source capture.
    #[error("FASTPQ transcript {entry_hash} has no applied source capture")]
    MissingSource {
        /// Transcript-map key whose source capture is absent.
        entry_hash: Hash,
    },
}

/// Immutable height context shared by every transaction of one block scope.
#[derive(Clone, Debug)]
pub struct FastpqBlockStartSourceContext {
    pub(crate) source: FastpqSourceStatementContextV1,
    pub(crate) lane_incarnations: BTreeMap<LaneId, Option<Hash>>,
}

impl FastpqBlockStartSourceContext {
    pub(crate) fn capture_transcript(
        &self,
        call_hash: Option<Hash>,
        batch_hash: Hash,
        lane_id: Option<LaneId>,
        dataspace_id: Option<DataSpaceId>,
        fragment_index: usize,
    ) -> Result<FastpqCapturedTranscriptSource, FastpqSourceCaptureError> {
        if call_hash.is_some_and(|call| call != batch_hash) {
            return Err(FastpqSourceCaptureError::ExecutionIdentityMismatch);
        }
        let dataspace_id = dataspace_id.unwrap_or(DataSpaceId::UNIVERSAL);
        let route = match lane_id {
            None => FastpqCapturedSourceRoute::Unrouted,
            Some(lane_id) => FastpqCapturedSourceRoute::Lane(FastpqSourceLaneV1 {
                lane_id,
                lane_incarnation: self
                    .lane_incarnations
                    .get(&lane_id)
                    .copied()
                    .flatten()
                    .ok_or(FastpqSourceCaptureError::MissingLaneIncarnation {
                        lane_id,
                        entry_hash: batch_hash,
                    })?,
            }),
        };
        Ok(FastpqCapturedTranscriptSource {
            source: self.source,
            entry_hash: batch_hash,
            route,
            dataspace_id,
            first_fragment_index: u64::try_from(fragment_index)
                .map_err(|_| FastpqSourceCaptureError::FragmentIndexOutOfRange)?,
            execution_kind: if call_hash.is_none() {
                FastpqSourceExecutionKindV1::ProtocolPurpose
            } else {
                FastpqSourceExecutionKindV1::ExecutionCall
            },
        })
    }
}

/// Rollback-local accumulator with sticky failure and a one-shot final capture boundary.
///
/// Transaction-local accumulators start open and are merged only when applied. Sealing the
/// block accumulator rejects every later applied occurrence, even an identical existing-key
/// capture. Final access requires a healthy seal; ordinary inspection remains available while
/// constructing the inventory. Neither accessor grants consensus finality or remote authority.
#[derive(Clone, Debug, Default)]
pub struct FastpqSourceCaptureAccumulator {
    entries: BTreeMap<Hash, FastpqCapturedTranscriptSource>,
    status: CaptureStatus,
}

// A seal and a failure are mutually exclusive. Latch the first failure
// in place of the seal, including its proof of the original dense projection.
// The weak reference keeps the allocation identity unique without retaining
// its contents, allocating a token or enlarging a State transaction.
#[derive(Clone, Debug, Default)]
enum CaptureStatus {
    #[default]
    Open,
    Sealed(OnceLock<Weak<FastpqSourceInventoryV1>>),
    Failed(FastpqSourceCaptureError),
}

impl FastpqSourceCaptureAccumulator {
    /// Whether recording fresh sources under these keys cannot change or fail the scope.
    pub(crate) fn accepts_new<'a>(&self, entry_hashes: impl IntoIterator<Item = &'a Hash>) -> bool {
        matches!(self.status, CaptureStatus::Open)
            && entry_hashes
                .into_iter()
                .all(|entry_hash| !self.entries.contains_key(entry_hash))
    }

    #[cfg(test)]
    /// Require an exact healthy, still-owned selection without transferring captures.
    /// Validation changes neither entries nor the seal/error state.
    pub(crate) fn validate_unsealed_selection(
        &self,
        entry_hashes: &BTreeSet<Hash>,
    ) -> Result<(), FastpqSourceCaptureError> {
        if let CaptureStatus::Failed(error) = self.status {
            return Err(error);
        }
        if matches!(self.status, CaptureStatus::Sealed(_)) {
            return Err(FastpqSourceCaptureError::CaptureAlreadySealed);
        }
        for entry_hash in entry_hashes {
            if !self.entries.contains_key(entry_hash) {
                return Err(FastpqSourceCaptureError::MissingSource {
                    entry_hash: *entry_hash,
                });
            }
        }
        Ok(())
    }

    #[cfg(test)]
    /// Transfer an exact set of captures with their transcripts before inventory sealing.
    /// A missing source, sealed scope or sticky failure leaves the accumulator unchanged.
    pub(crate) fn take_unsealed_sources(
        &mut self,
        entry_hashes: &BTreeSet<Hash>,
    ) -> Result<BTreeMap<Hash, FastpqCapturedTranscriptSource>, FastpqSourceCaptureError> {
        self.validate_unsealed_selection(entry_hashes)?;
        Ok(entry_hashes
            .iter()
            .filter_map(|entry_hash| {
                self.entries
                    .remove(entry_hash)
                    .map(|source| (*entry_hash, source))
            })
            .collect())
    }

    /// Seal a healthy capture boundary once, preserving any existing sticky failure.
    /// A repeated seal is an error but does not invalidate an already healthy sealed map.
    pub(crate) fn seal(&mut self) -> Result<(), FastpqSourceCaptureError> {
        if let CaptureStatus::Failed(error) = self.status {
            return Err(error);
        }
        if matches!(self.status, CaptureStatus::Sealed(_)) {
            return Err(FastpqSourceCaptureError::CaptureAlreadySealed);
        }
        self.status = CaptureStatus::Sealed(OnceLock::new());
        Ok(())
    }

    /// Borrow the complete final map only after successful sealing and without a later failure.
    pub(crate) fn sealed_sources(
        &self,
    ) -> Result<&BTreeMap<Hash, FastpqCapturedTranscriptSource>, FastpqSourceCaptureError> {
        if let CaptureStatus::Failed(error) = self.status {
            return Err(error);
        }
        if !matches!(self.status, CaptureStatus::Sealed(_)) {
            return Err(FastpqSourceCaptureError::CaptureNotSealed);
        }
        Ok(&self.entries)
    }

    /// Keep the agreement that the census of a dense `inventory` established, so
    /// that the first read below does not look up every entry a second time.
    ///
    /// The caller compared each entry with the capture of its own call, and
    /// neither side can change after sealing. Mutable bindings are never kept.
    pub(crate) fn latch_projection(&self, inventory: &Arc<FastpqSourceInventoryV1>) {
        if let CaptureStatus::Sealed(verified) = &self.status
            && !self.entries.is_empty()
            && self.entries.len() == inventory.entries().len()
        {
            let _ = verified.set(Arc::downgrade(inventory));
        }
    }

    /// Compare every mutable data space binding on every read. Once the
    /// complete sealed map and the immutable inventory agree one-to-one,
    /// their keys, routes, kinds and source identities cannot change. The
    /// two maps share Hash order, even when execution order is different.
    /// Sparse inventories and mismatches use the original ordered checks.
    pub(crate) fn verify_projection(
        &self,
        inventory: &Arc<FastpqSourceInventoryV1>,
        tx_set_hash: Option<[u8; 32]>,
        dataspaces: &BTreeMap<Hash, DataSpaceId>,
    ) -> Result<(), String> {
        let captures = self.sealed_sources().map_err(|error| error.to_string())?;
        let CaptureStatus::Sealed(verified) = &self.status else {
            unreachable!("sealed_sources checked the capture state")
        };
        // A single ordered comparison binds every captured data space even
        // on the first read. On a miss retain the individual lookups below
        // so an earlier error in execution order still takes precedence.
        let matching_spaces = tx_set_hash == Some(inventory.tx_set_hash())
            && dataspaces.len() == inventory.entries().len()
            && captures.len() == dataspaces.len()
            && captures
                .iter()
                .map(|(key, entry)| (key, &entry.dataspace_id))
                .eq(dataspaces);
        if matching_spaces
            && verified
                .get()
                .is_some_and(|original| original.as_ptr() == Arc::as_ptr(inventory))
        {
            return Ok(());
        }
        if !inventory
            .transcript_entry_hashes()
            .iter()
            .eq(captures.keys())
        {
            return Err("FASTPQ witness capture keys differ from the owned inventory".into());
        }
        if tx_set_hash != Some(inventory.tx_set_hash())
            || dataspaces.len() != inventory.entries().len()
        {
            return Err(
                "FASTPQ witness capture source caches differ from the owned inventory".into(),
            );
        }
        let mut dense = captures.len() == inventory.entries().len();
        for entry in inventory.entries() {
            let captured = captures.get(&entry.entry_hash);
            let space = if matching_spaces {
                captured.map(|row| &row.dataspace_id)
            } else {
                dataspaces.get(&entry.entry_hash)
            };
            if space != Some(&entry.dataspace_id) {
                return Err(
                    "FASTPQ witness capture dataspace cache differs from the owned inventory"
                        .into(),
                );
            }
            let Some(captured) = captured else {
                dense = false;
                continue;
            };
            if captured.source() != inventory.source()
                || captured.entry_hash() != entry.entry_hash
                || captured.route() != entry.route
                || (!matching_spaces && captured.dataspace_id() != entry.dataspace_id)
                || captured.execution_kind() != entry.execution_kind
            {
                return Err(
                    "FASTPQ witness capture execution source differs from the owned inventory"
                        .into(),
                );
            }
        }
        if dense && !captures.is_empty() && verified.get().is_none() {
            let _ = verified.set(Arc::downgrade(inventory));
        }
        Ok(())
    }

    /// Record one local occurrence, latching any failure or attempted post-seal application.
    pub(crate) fn record(
        &mut self,
        captured: Result<FastpqCapturedTranscriptSource, FastpqSourceCaptureError>,
    ) {
        if matches!(self.status, CaptureStatus::Failed(_)) {
            return;
        }
        if matches!(self.status, CaptureStatus::Sealed(_)) {
            self.entries.clear();
            self.status = CaptureStatus::Failed(FastpqSourceCaptureError::AppliedAfterSeal);
            return;
        }
        let captured = match captured {
            Ok(captured) => captured,
            Err(error) => {
                self.entries.clear();
                self.status = CaptureStatus::Failed(error);
                return;
            }
        };
        let previous = match self.entries.entry(captured.entry_hash) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(captured);
                return;
            }
            std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
        };
        if previous.source != captured.source
            || previous.route != captured.route
            || previous.dataspace_id != captured.dataspace_id
            || previous.execution_kind != captured.execution_kind
        {
            self.entries.clear();
            self.status = CaptureStatus::Failed(FastpqSourceCaptureError::ConflictingSource {
                entry_hash: captured.entry_hash,
            });
            return;
        }
        previous.first_fragment_index = previous
            .first_fragment_index
            .min(captured.first_fragment_index);
    }

    /// Apply another local capture scope without propagating its sealed-state bit.
    /// Healthy empty scopes are inert; any nonempty or failed scope applied after sealing
    /// invalidates the destination even if it would introduce no new map keys.
    pub(crate) fn merge(&mut self, other: Self) {
        if matches!(self.status, CaptureStatus::Failed(_)) {
            return;
        }
        if matches!(self.status, CaptureStatus::Sealed(_)) {
            if matches!(other.status, CaptureStatus::Failed(_)) || !other.entries.is_empty() {
                self.record(Err(FastpqSourceCaptureError::AppliedAfterSeal));
            }
            return;
        }
        if let CaptureStatus::Failed(error) = other.status {
            self.record(Err(error));
        } else {
            for entry in other.entries.into_values() {
                self.record(Ok(entry));
            }
        }
    }

    /// Inspect a healthy map during inventory construction, without requiring its final seal.
    pub(crate) fn sources(
        &self,
    ) -> Result<&BTreeMap<Hash, FastpqCapturedTranscriptSource>, &FastpqSourceCaptureError> {
        match &self.status {
            CaptureStatus::Failed(error) => Err(error),
            CaptureStatus::Open | CaptureStatus::Sealed(_) => Ok(&self.entries),
        }
    }
}

#[cfg(test)]
mod tests;
