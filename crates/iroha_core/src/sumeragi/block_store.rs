//! Kura's committed store: original signed availability, full certificates and result frames.
//!
//! One canonical SignedBlockWire carries the exact original availability frame and CommitQC.
//! Publication binds opaque body custody to independently authenticated historical authority.
//! Reads retain their original frame and funded decode/restoration work across local refusal;
//! an unreadable committed slot is an error, never an absent entry.
//! Metadata reads authenticate the historical QC, complete executed-result commitment, streamed
//! proposal identity and original signed availability table without allocating a proposal body
//! or regenerating RS16 rows. They return evidence, never available-payload custody. Body reads
//! still verify the complete re-encoded codeword before granting that custody. Both projections
//! retain the original read owner on refusal, including when callers switch projections.

use super::{
    availability_schedule::{AvailabilitySchedule, resolve_source},
    body_read::{BodyReadError, BodyReadJob, BodyReader},
    driver::{SharedCrypto, serve, traits::BlockStore},
};
use crate::execution_attempt::ExecutionAttemptError as Attempt;
use crate::kura::Kura;
use iroha_allocation::AllocationBudget;
#[cfg(test)]
use iroha_data_model::block::CommitCertificate;
use iroha_data_model::{
    block::{SharedSignedBlock, SignedBlock},
    sumeragi_finality::result_of_preimage,
};
use iroha_sumeragi::{
    availability::{AvailabilitySource, AvailableBody},
    crypto::Verifier,
    message::{BlockHeader, PayloadManifest, Qc, SyncEntry},
    types::Hash32,
};
use parking_lot::Mutex;
use std::{io, num::NonZeroUsize, sync::Arc};
#[path = "block_store/body_read.rs"]
mod body_read;
#[path = "block_store/certificate_read.rs"]
pub(super) mod certificate_read;
#[path = "block_store/committed_read.rs"]
mod committed_read;
#[path = "block_store/execution.rs"]
mod execution;
#[path = "block_store/keyed_read.rs"]
mod keyed_read;
#[path = "block_store/publication.rs"]
mod publication;
use super::executor::witnessed_block::PreparedWireIdentity;
use committed_read::CommittedRead;

/// A block the executor prepared for commit: what the block store writes for it.
#[derive(Clone, Debug)]
pub struct StagedBlock {
    /// Core block hash of the committed block.
    pub block_hash: Hash32,
    /// The original prepared result-bearing frame, including its exact certificate.
    pub executed: SharedSignedBlock,
}

/// The original measured graph stays immutable while the authorization owns its handle.
/// Under a codec budget the final traversal still owes its full work and refusal checks.
pub(crate) fn can_reuse_publication_wire(
    measured: &SharedSignedBlock,
    block: &SharedSignedBlock,
    wire_bytes: u64,
    archive_limit: u64,
) -> bool {
    // The limit covers the payload. Close to the boundary, let the codec check its
    // exact prefix, header and padding and return the original acceptance or refusal.
    wire_bytes <= archive_limit
        && SharedSignedBlock::ptr_eq(measured, block)
        && !norito::core::decode_limits_active()
        && !norito::core::encode_work_accounting_active()
}

/// Borrow the prepared tree check through this one store call. Kura cannot
/// manufacture a preparation or carry it across a reload of the same bytes.
pub(crate) struct PreparedIndexWitness<'block> {
    pub(super) block: &'block SharedSignedBlock,
    pub(super) prepared: &'block PreparedWireIdentity,
    /// Only the successful append validator can bind the original comparison
    /// to a structural check. A staging or preparation alone cannot mint it.
    pub(super) checked: Option<publication::CheckedStructure<'block>>,
    /// The canonical writer independently checks the allocation and codec
    /// scope. The proposal never supplies a Merkle or durability verdict.
    pub(crate) proposal:
        Option<&'block iroha_data_model::sumeragi_finality::ComparedProposal<'block>>,
}

impl PreparedIndexWitness<'_> {
    /// Both links must lead to the original immutable graph. Recheck the
    /// current codec scope at the index insertion, after durable I/O.
    pub(crate) fn covers(&self, indexed: &SignedBlock) -> bool {
        use iroha_data_model::block::execution_output::ExecutionOutputV1;

        std::ptr::eq(self.block.as_ref(), indexed)
            && self.prepared.for_block(self.block).is_some()
            && norito::core::unmetered_encode_root()
            && norito::core::effective_decode_flags().is_none()
            // Restrict reuse to closed Network results. In particular, no
            // user-supplied trigger instruction codec is skipped here.
            && indexed.execution_outputs().iter().all(|output| {
                matches!(output, ExecutionOutputV1::Network(row)
                    if matches!(&*row.result, Ok(steps) if steps.is_empty())
                        && row.result.batch_transfer_outcomes().is_empty()
                        && row.result.contract_events().is_empty()
                        && row.completions.is_empty())
            })
    }
}

/// The measured certificate-free identity of this exact, successfully appended graph.
/// Only a fresh, successful Kura publication may record the measurement.
pub(crate) struct AppendedWireIdentity<'block> {
    block: &'block SharedSignedBlock,
    identity: (u64, iroha_crypto::Hash),
}

impl AppendedWireIdentity<'_> {
    /// Borrow the original graph alongside the measurement taken before its durable write.
    pub(crate) fn measurement(&self) -> (&SharedSignedBlock, (u64, iroha_crypto::Hash)) {
        (self.block, self.identity)
    }
}

#[derive(Debug)]
struct StagingSlot {
    staged: StagedBlock,
    prepared: Option<PreparedWireIdentity>,
    appended: Option<(u64, iroha_crypto::Hash)>,
}

/// The single-slot hand-off from the executor worker's `prepare` to the driver's
/// block-store `append`. Both retain the same certified frame through retries.
#[derive(Clone, Debug, Default)]
pub struct Staging {
    slot: Arc<Mutex<Option<StagingSlot>>>,
}

impl Staging {
    /// An empty slot.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Stage `block`, replacing whatever was staged.
    pub fn stage(&self, block: StagedBlock) {
        self.replace(block, None);
    }

    pub(super) fn stage_prepared(&self, block: StagedBlock, prepared: &PreparedWireIdentity) {
        self.replace(block, Some(prepared.clone()));
    }

    fn replace(&self, block: StagedBlock, prepared: Option<PreparedWireIdentity>) {
        // Prepare can repeat after durable append. Carry the store's existing
        // measurement across that retry only for the same certified allocation
        // and an agreeing, witness-checked prepare. A prepare never creates an
        // append receipt, even if another allocation has identical wire bytes.
        let measured = prepared
            .as_ref()
            .and_then(|wire| wire.for_block(&block.executed));
        let mut slot = self.slot.lock();
        let appended = slot.as_ref().and_then(|old| {
            old.appended.filter(|identity| {
                Some(*identity) == measured
                    && old.staged.block_hash == block.block_hash
                    && SharedSignedBlock::ptr_eq(&old.staged.executed, &block.executed)
            })
        });
        let retired = slot.replace(StagingSlot {
            staged: block,
            prepared,
            appended,
        });
        drop(slot);
        drop(retired);
    }

    /// The staged block of `block_hash`, if that is what is staged.
    #[must_use]
    pub fn get(&self, block_hash: &Hash32) -> Option<StagedBlock> {
        self.slot
            .lock()
            .as_ref()
            .map(|slot| &slot.staged)
            .filter(|staged| staged.block_hash == *block_hash)
            .cloned()
    }

    fn get_for_append(
        &self,
        block_hash: &Hash32,
    ) -> Option<(StagedBlock, Option<PreparedWireIdentity>)> {
        let slot = self.slot.lock();
        let slot = slot
            .as_ref()
            .filter(|slot| slot.staged.block_hash == *block_hash)?;
        Some((slot.staged.clone(), slot.prepared.clone()))
    }

    // Do not attach an acknowledgment to a different slot occupant if staging
    // changed while the store was validating or writing the original.
    fn record_append(&self, staged: &StagedBlock, identity: (u64, iroha_crypto::Hash)) {
        let Some(mut slot) = self.slot.try_lock() else {
            return;
        };
        if let Some(slot) = slot.as_mut()
            && slot.staged.block_hash == staged.block_hash
            && SharedSignedBlock::ptr_eq(&slot.staged.executed, &staged.executed)
        {
            slot.appended = Some(identity);
        }
    }

    /// Borrow a successful append measurement only while the caller retains that graph.
    pub(super) fn appended_identity<'block>(
        &self,
        staged: &'block StagedBlock,
    ) -> Option<AppendedWireIdentity<'block>> {
        let slot = self.slot.try_lock()?;
        let slot = slot.as_ref()?;
        if slot.staged.block_hash != staged.block_hash
            || !SharedSignedBlock::ptr_eq(&slot.staged.executed, &staged.executed)
        {
            return None;
        }
        Some(AppendedWireIdentity {
            block: &staged.executed,
            identity: slot.appended?,
        })
    }

    /// Drop the staged block.
    pub fn clear(&self) {
        *self.slot.lock() = None;
    }
}

/// An explicitly untrusted certificate for read-only verification fixtures.
/// Production publication uses the executor's original charged buffers.
///
/// # Errors
/// A Norito encoding failure.
#[cfg(test)]
pub(crate) fn commit_certificate(
    header: &BlockHeader,
    commit_qc: &Qc,
    result_preimage: Vec<u8>,
    availability: Vec<u8>,
) -> Result<CommitCertificate, norito::Error> {
    Ok(CommitCertificate::from_untrusted_parts(
        norito::encode_canonical(header)?,
        norito::encode_canonical(commit_qc)?,
        result_preimage,
        availability,
    ))
}

/// Parse untrusted header and QC bytes for certificate-mutation tests. Parsing grants no custody.
///
/// # Errors
/// A part is not one canonical frame.
#[cfg(test)]
pub(crate) fn decode_certificate(
    certificate: &CommitCertificate,
) -> Result<(BlockHeader, Qc), norito::Error> {
    Ok((
        norito::decode_canonical(certificate.consensus_header())?,
        norito::decode_canonical(certificate.commit_qc())?,
    ))
}

/// Kura and the independent authority and allocation owners for one native root instance.
pub struct KuraBlockStore {
    kura: Arc<Kura>,
    hasher: SharedCrypto,
    genesis_height: u64,
    root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
    staging: Staging,
    execution_budget: AllocationBudget,
    schedule: Arc<dyn AvailabilitySchedule>,

    read: Mutex<Option<CommittedRead>>,
}
impl KuraBlockStore {
    /// Bind Kura to the original State pool and its independently authenticated schedule.
    /// `root_scope` must come from that same root's opaque execution tip or original signed
    /// genesis authority; result bytes never select their own scope.
    #[must_use]
    pub fn new(
        kura: Arc<Kura>,
        hasher: SharedCrypto,
        genesis_height: u64,
        root_scope: iroha_data_model::block::consensus::SumeragiRootScope,
        staging: Staging,
        execution_budget: AllocationBudget,
        schedule: Arc<dyn AvailabilitySchedule>,
    ) -> Self {
        Self {
            kura,
            hasher,
            genesis_height,
            root_scope,
            staging,
            execution_budget,
            schedule,
            read: Mutex::new(None),
        }
    }
    /// The executor's original prepared-frame handoff.
    #[must_use]
    pub fn staging(&self) -> &Staging {
        &self.staging
    }

    fn stored(
        &self,
        height: u64,
    ) -> Result<Option<iroha_data_model::block::SharedSignedBlock>, Attempt<io::Error>> {
        if height <= self.genesis_height || height > self.height() {
            return Ok(None);
        }
        if self
            .kura
            .verified_adoption()
            .is_some_and(|a| height <= a.record().height)
        {
            return Err(invalid("adopted history has no current body or sync entry").into());
        }
        let index = usize::try_from(height)
            .ok()
            .and_then(NonZeroUsize::new)
            .ok_or_else(|| invalid("committed height exceeds host index range"))?;
        // A known committed slot cannot become absence or erase its original local refusal.
        self.kura
            .get_block(index, &self.execution_budget)
            .map_err(|error| error.map_rejection(io::Error::other))?
            .map(Some)
            .ok_or_else(|| invalid("committed Kura slot cannot be read").into())
    }

    /// Restore original signed body custody and the exact original certificate.
    ///
    /// # Errors
    /// Corruption, invalid authority or I/O. `WouldBlock` retains the same original read owner.
    pub fn committed_body(
        &self,
        height: u64,
    ) -> Result<Option<(AvailableBody, Qc)>, Attempt<io::Error>> {
        self.read_committed(height, CommittedRead::poll)
    }

    /// Resume the original read owner, including when callers switch read projections.
    fn read_committed<T>(
        &self,
        height: u64,
        poll: impl Fn(&mut CommittedRead) -> Result<T, Attempt<io::Error>>,
    ) -> Result<Option<T>, Attempt<io::Error>> {
        let mut slot = self
            .read
            .try_lock()
            .ok_or_else(|| busy("committed read is busy"))?;
        if slot.as_ref().is_some_and(|read| read.height() != height) {
            // Finish the existing owner first; no partial backing is discarded by a new height.
            match poll(slot.as_mut().expect("existing original read")) {
                Ok(_) => *slot = None,
                Err(error) => {
                    if error.io_kind() != io::ErrorKind::WouldBlock {
                        *slot = None;
                    }
                    return Err(error);
                }
            }
        }
        if slot.is_none() {
            let Some(block) = self.stored(height)? else {
                return Ok(None);
            };
            *slot = Some(CommittedRead::new(
                block,
                height,
                self.execution_budget.clone(),
                self.hasher.clone(),
                self.schedule.clone(),
                self.root_scope,
            ));
        }
        match poll(slot.as_mut().expect("retained original committed read")) {
            Ok(value) => {
                *slot = None;
                Ok(Some(value))
            }
            Err(error) => {
                if error.io_kind() != io::ErrorKind::WouldBlock {
                    *slot = None;
                }
                Err(error)
            }
        }
    }

    /// Observe the exact retained source/table/witness owners of a refused certificate read.
    /// This test-only observation does not change the read phase or its allocation budget.
    #[cfg(test)]
    pub(crate) fn pending_certificate_read_for_test(
        &self,
    ) -> Option<(*const SignedBlock, Option<*const u8>)> {
        self.read
            .lock()
            .as_ref()?
            .retained_certificate_owners_for_test()
    }

    /// Authenticate stored metadata against the historical authority and executed result.
    /// Does not reconstruct payload custody or regenerate RS16 rows.
    ///
    /// # Errors
    /// Metadata or stored-result corruption, I/O, invalid authority or local resource refusal.
    /// Refusal retains the original read owner; complete codeword checks belong to body reads.
    pub fn certified(&self, height: u64) -> Result<Option<(BlockHeader, Qc)>, Attempt<io::Error>> {
        if let Some(approved) = self
            .kura
            .verified_adoption()
            .filter(|a| height == a.record().height)
        {
            let header = self
                .header(height)?
                .ok_or_else(|| invalid("missing approved decision header"))?;
            return Ok(Some((header, approved.facts().commit_qc.clone())));
        }
        Ok(self
            .entry(height)?
            .map(|entry| (entry.manifest.header, entry.commit_qc)))
    }
    /// The authenticated header, or genuine absence above tip or at genesis.
    ///
    /// # Errors
    /// Corruption, I/O, authority or resource refusal.
    pub fn header(&self, height: u64) -> Result<Option<BlockHeader>, Attempt<io::Error>> {
        if height > self.genesis_height
            && self
                .kura
                .verified_adoption()
                .is_some_and(|a| height <= a.record().height)
        {
            return self
                .startup_headers(height, height)?
                .and_then(|mut headers| headers.pop())
                .map(Some)
                .ok_or_else(|| invalid("approved header is outside the retained history").into());
        }
        Ok(self.certified(height)?.map(|(header, _)| header))
    }
    /// The committed tip above genesis.
    ///
    /// # Errors
    /// Corruption, I/O, authority or resource refusal.
    pub fn tip(&self) -> Result<Option<SyncEntry>, Attempt<io::Error>> {
        self.entry(self.height())
    }
    /// The last count authenticated headers, oldest first.
    ///
    /// # Errors
    /// Missing committed slots or any read failure.
    pub fn recent_headers(&self, count: u64) -> Result<Vec<BlockHeader>, Attempt<io::Error>> {
        let tip = self.height();
        let first = tip
            .saturating_sub(count)
            .saturating_add(1)
            .max(self.genesis_height.saturating_add(1));
        (first..=tip)
            .map(|height| {
                self.header(height)?
                    .ok_or_else(|| invalid("missing committed header").into())
            })
            .collect()
    }
    /// Bounded consecutive metadata serving, preserving local errors.
    ///
    /// # Errors
    /// Corruption, I/O, authority or resource refusal.
    pub fn entries(
        &self,
        from_height: u64,
        max_count: u16,
        max_bytes: u32,
    ) -> Result<Vec<SyncEntry>, Attempt<io::Error>> {
        serve::entries(self, from_height, max_count, max_bytes)
    }
}
fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}
fn busy(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::WouldBlock, message)
}
impl BodyReader for KuraBlockStore {
    fn begin_read(
        &self,
        source: AvailabilitySource,
    ) -> Result<Box<dyn BodyReadJob>, BodyReadError> {
        let independent = self
            .availability_source(source.height(), source.block_hash())
            .map_err(BodyReadError::from_attempt)?
            .ok_or_else(|| BodyReadError::Io(busy("historical body authority unavailable")))?;
        if source != independent {
            return Err(BodyReadError::Io(invalid(
                "body read uses another historical authority",
            )));
        }
        let block = self
            .stored(source.height())
            .map_err(BodyReadError::from_attempt)?;
        Ok(Box::new(keyed_read::KeyedRead::new(
            source,
            block,
            self.execution_budget.clone(),
            self.hasher.clone(),
            self.schedule.clone(),
            self.root_scope,
        )))
    }
}
impl BlockStore for KuraBlockStore {
    fn retired_publication(
        self: std::sync::Arc<Self>,
    ) -> Option<std::sync::Arc<dyn crate::sumeragi::driver::traits::RetiredPublication>> {
        None
    }
    fn committed_body(
        &self,
        height: u64,
    ) -> Result<Option<(AvailableBody, Qc)>, Attempt<io::Error>> {
        Self::committed_body(self, height)
    }
    fn height(&self) -> u64 {
        u64::try_from(self.kura.blocks_count())
            .unwrap_or(u64::MAX)
            .max(self.genesis_height)
    }
    fn first_servable_height(&self) -> u64 {
        self.kura.first_retained_height()
    }
    fn lane_cut_tip(&self) -> Option<crate::sumeragi::lanes::original::LaneCutTip> {
        None
    }
    fn availability_source(
        &self,
        height: u64,
        hash: Hash32,
    ) -> Result<Option<AvailabilitySource>, Attempt<io::Error>> {
        resolve_source(&*self.schedule, self.schedule.instance(), height, hash)
    }
    fn entry(&self, height: u64) -> Result<Option<SyncEntry>, Attempt<io::Error>> {
        self.read_committed(height, CommittedRead::poll_metadata)
    }
    fn startup_headers(
        &self,
        first: u64,
        last: u64,
    ) -> Result<Option<Vec<BlockHeader>>, Attempt<io::Error>> {
        let floor = if let Some(approval) = self.kura.verified_adoption() {
            approval.record().height
        } else if self.kura.has_taira_archive() {
            self.kura
                .taira_archived_parent()
                .ok_or_else(|| invalid("Taira startup lacks an audited archive boundary"))?
                .height()
        } else if let Some(floor) = self.kura.checkpoint_prefix_height() {
            floor
        } else {
            return Ok(None);
        };
        if first > last || first > floor {
            return Ok(None);
        }
        let prefix_end = last.min(floor);
        let prefix = self
            .schedule
            .checkpoint_headers(first, prefix_end)?
            .ok_or_else(|| {
                invalid("startup prefix has no independently authenticated header authority")
            })?;
        if prefix_end == last {
            return Ok(Some(prefix));
        }
        let count =
            usize::try_from(last - first + 1).map_err(|error| invalid(error.to_string()))?;
        let layout = std::alloc::Layout::array::<BlockHeader>(count)
            .map_err(|error| invalid(error.to_string()))?;
        norito::core::classify_decode_attempt(|| {
            norito::core::reserve_decode_allocation(layout.size())
        })
        .map_err(|error| {
            crate::execution_attempt::canonical_decode_attempt_error(error, |error| {
                invalid(error.to_string())
            })
        })?;
        let mut headers = Vec::new();
        headers.try_reserve_exact(count).map_err(|original| {
            Attempt::Deferred(
                iroha_allocation::AllocatorRefusal::from_vec_reserve(original, layout).into(),
            )
        })?;
        headers.extend(prefix);
        for height in prefix_end + 1..=last {
            headers.push(
                self.header(height)?
                    .ok_or_else(|| invalid("missing original post-checkpoint startup header"))?,
            );
        }
        Ok(Some(headers))
    }
    fn append(&self, body: &AvailableBody, qc: &Qc) -> Result<(), Attempt<io::Error>> {
        self.write(body, qc)
    }
}

#[cfg(test)]
#[path = "block_store/tests.rs"]
mod tests;
