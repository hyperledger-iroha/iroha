//! Borrow the immutable output map column while the executed wire is hashed.
//! The recorder still owns all validation, writes, private paths and D7 custody.

use super::{FastpqSourceInventoryV1, Hash, OwnedExecutionSources, StateBlock, TransferTranscript};
use crate::state::output_publication::StagedEvents;
use iroha_allocation::{AllocationBudget, ChargedBuffer};
use iroha_crypto::HashOf;
use iroha_data_model::{
    account::address::{ChainDiscriminantGuard, chain_discriminant},
    block::{
        OutputProposal, SetExecutionOutputsError, SignedBlock, consensus::ExecWitness,
        execution_output::ExecutionOutputV1, output_budget::ExecutionOutputLimits,
    },
    nexus::{AxtEnvelopeRecord, AxtPolicySnapshot},
};
use iroha_model_base::topology::DataSpaceId;
use norito::core::{self as codec, Encoder, Error, SerializePayload};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    sync::Arc,
};

/// Same fixed witness scratch geometry as the typed bundle writer.
const PER_CHUNK: usize = 8;
/// The used-length field is included in the original eight-row charge.
const BYTES: usize = 768 * PER_CHUNK - size_of::<u16>();

#[cfg(test)]
std::thread_local! {
    /// Successful shared commitments returned to this capture thread alone.
    static SHARED_HASHES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Consecutive compact vector elements. The vector count belongs to the writer.
struct Chunk {
    /// Initialized witness element prefixes and bare map pairs.
    bytes: [u8; BYTES],
    /// Exact used prefix of the fixed buffer.
    len: u16,
}

/// A move-only cache. The sole producer receives borrowed slices directly
/// from the checked block writer. It never reconstructs authority from keys.
pub(in crate::state) struct WitnessFrames {
    /// Optional single-use handoff alongside this installation. Event
    /// identity is checked separately and never authenticates these bytes.
    events: Option<StagedEvents>,
    /// Number of elements, independent of the number of chunks.
    count: u64,
    /// The archive limit at both ends of staging.
    limit: u64,
    /// Address profile under which the original fields were written.
    chain: u16,
    /// Original witness scratch credit, released on any miss or after hashing.
    chunks: ChargedBuffer<Chunk>,
}

/// Only a root compact traversal can replace a complete nested vector.
fn eligible() -> bool {
    codec::unmetered_encode_root()
        && codec::effective_decode_flags().is_none()
        && !codec::prepaid_validation_active()
        && codec::default_encode_flags() == codec::header_flags::COMPACT_LEN
}

impl WitnessFrames {
    /// Check the original credit before giving a worker the hash job.
    fn reserve(count: usize, budget: &AllocationBudget) -> Option<Self> {
        if !eligible() {
            return None;
        }
        Some(Self {
            events: None,
            count: u64::try_from(count).ok()?,
            limit: codec::max_archive_len(),
            chain: chain_discriminant(),
            chunks: ChargedBuffer::new(count.div_ceil(PER_CHUNK), budget).ok()?,
        })
    }

    /// Reframe without serializing any key, occurrence or private path again.
    /// No partial sequence survives a short iterator, oversized chunk or refusal.
    fn fill(mut self, entries: &mut dyn ExactSizeIterator<Item = &[u8]>) -> Option<Self> {
        let count = entries.len();
        if !self.chunks.as_slice().is_empty() || !self.current(self.limit, count) {
            return None;
        }
        for start in (0..count).step_by(PER_CHUNK) {
            self.chunks.push_reserved(Chunk {
                bytes: [0; BYTES],
                len: 0,
            });
            let chunk = self.chunks.as_mut_slice().last_mut()?;
            let mut dst = &mut chunk.bytes[..];
            for _ in 0..PER_CHUNK.min(count - start) {
                let entry = entries.next()?;
                codec::write_varint_len(&mut dst, u64::try_from(entry.len()).ok()?).ok()?;
                dst.write_all(entry).ok()?;
            }
            chunk.len = u16::try_from(BYTES - dst.len()).ok()?;
        }
        (entries.next().is_none() && self.current(self.limit, count)).then_some(self)
    }

    /// All original codec conditions must hold at claim and at emission.
    pub(super) fn current(&self, limit: u64, count: usize) -> bool {
        eligible()
            && self.limit == limit
            && self.limit == codec::max_archive_len()
            && self.chain == chain_discriminant()
            && usize::try_from(self.count).ok() == Some(count)
    }

    /// Whether these complete elements can still stand for the wire's bundles
    /// on this thread.
    pub(in crate::state) fn ready(&self, wire: &ExecWitness) -> bool {
        self.chunks.as_slice().len() == self.chunks.capacity()
            && self.current(self.limit, wire.fastpq_transcripts.len())
    }

    /// Consume only alongside the untouched bundles moved by finish_with_frames.
    /// The ordinary synthetic writes and final D7 write are already installed.
    /// Any refusal releases the scratch before the caller retries the typed path.
    pub(in crate::state) fn try_hash(self, wire: &ExecWitness) -> Option<HashOf<ExecWitness>> {
        let hash = self.hash(wire);
        #[cfg(test)]
        SHARED_HASHES.set(SHARED_HASHES.get() + usize::from(hash.is_some()));
        hash
    }

    /// The same commitment from a worker while the caller runs `work`. Only the
    /// immutable wire and elements cross threads, and both threads join here. A
    /// worker's panic resumes on the caller. A miss is not a verdict: the caller
    /// has the scratch back and must hash the typed wire itself.
    pub(in crate::state) fn hash_during<T>(
        self,
        wire: &ExecWitness,
        pool: &rayon::ThreadPool,
        work: impl FnOnce() -> T,
    ) -> (Option<HashOf<ExecWitness>>, T) {
        let mut hash = None;
        let output = pool.in_place_scope(|scope| {
            let (frames, destination) = (&self, &mut hash);
            scope.spawn(move |_| {
                #[cfg(test)]
                tests::worker_fault();
                let _profile = ChainDiscriminantGuard::enter(frames.chain);
                *destination = frames.hash(wire);
            });
            work()
        });
        #[cfg(test)]
        SHARED_HASHES.set(SHARED_HASHES.get() + usize::from(hash.is_some()));
        (hash, output)
    }

    /// Recheck every codec condition on the thread that emits the bytes.
    fn hash(&self, wire: &ExecWitness) -> Option<HashOf<ExecWitness>> {
        if !self.ready(wire) {
            return None;
        }
        let original = WitnessPayload { wire, frames: self };
        let digest =
            Hash::from(HashOf::try_new(&codec::RepeatedImmutablePayload::new(&original)).ok()?);
        self.current(self.limit, wire.fastpq_transcripts.len())
            .then(|| HashOf::from_untyped_unchecked(digest))
    }
}

impl SerializePayload for WitnessFrames {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        codec::write_seq_len(writer, self.count)?;
        for chunk in self.chunks.as_slice() {
            writer.write_all(&chunk.bytes[..usize::from(chunk.len)])?;
        }
        Ok(())
    }
}

/// The original four bare V1 fields, with only the transcript sequence staged.
struct WitnessPayload<'a> {
    /// Actual retained graph, including the completed write inventory.
    wire: &'a ExecWitness,
    /// Complete immutable elements from the matching installation.
    frames: &'a WitnessFrames,
}

impl SerializePayload for WitnessPayload<'_> {
    fn serialize(&self, writer: &mut Encoder<'_>) -> Result<(), Error> {
        let ExecWitness {
            reads,
            writes,
            fastpq_transcripts: _,
            fastpq_batches,
        } = self.wire;
        codec::write_len_prefixed(writer, reads)?;
        codec::write_len_prefixed(writer, writes)?;
        codec::write_len_prefixed(writer, self.frames)?;
        codec::write_len_prefixed(writer, fastpq_batches)
    }
}

/// Keep the transfer of original map fields on State. Only the immutable
/// certificate-free wire projection runs on a worker. Always join before
/// testing the wire limit or releasing the borrowed result backing.
fn prepare_during_hash(
    pool: &rayon::ThreadPool,
    hash: &mut (dyn FnMut() + Send),
    entries: &mut dyn ExactSizeIterator<Item = &[u8]>,
    budget: &AllocationBudget,
) -> Option<WitnessFrames> {
    let Some(frames) = WitnessFrames::reserve(entries.len(), budget) else {
        hash();
        return None;
    };
    pool.in_place_scope(|scope| {
        scope.spawn(move |_| hash());
        frames.fill(entries)
    })
}

/// Only the map taken immediately after synchronizing the recorder can
/// supply reusable witness bytes. No caller can substitute an equal-key map.
pub(in crate::state) struct OutputTranscripts {
    /// Exact map for the block setter, including the private paths.
    map: BTreeMap<Hash, Vec<TransferTranscript>>,
    /// The inventory the recorder received in the same operation.
    owner: Option<Arc<FastpqSourceInventoryV1>>,
}

impl StateBlock<'_> {
    /// Only a verified installation has a frame slot belonging to the same
    /// inventory. On a typed fallback the provisional event owner drops here.
    pub(in crate::state) fn stage_publication_events(&self, events: StagedEvents) {
        if let Some(seal) = &self.fastpq_source_quota_seal
            && let Ok(mut slot) = seal.transcript_frames.lock()
            && let Some(frames) = slot.as_mut()
        {
            frames.events = Some(events);
        }
    }

    /// Move the provisional owner to the capture stack before any check
    /// can refuse. Never take or retire the transcript credit here.
    pub(in crate::state) fn take_publication_events(&self) -> Option<StagedEvents> {
        let seal = self.fastpq_source_quota_seal.as_ref()?;
        let events = seal
            .transcript_frames
            .lock()
            .ok()?
            .as_mut()?
            .events
            .take()?;
        let inventory = self.fastpq_source_inventory.as_ref()?.as_ref().ok()?;
        Arc::ptr_eq(&seal.inventory, inventory).then_some(events)
    }

    /// Finish the original inventory and move its map without an intervening
    /// mutable borrow by the caller.
    ///
    /// # Errors
    /// Propagates the original inventory or source admission failure.
    pub(in crate::state) fn finalize_source_output_transcripts(
        &mut self,
        sources: &OwnedExecutionSources,
        pending: Option<crate::fastpq::PendingTransferTranscriptDigests>,
    ) -> Result<OutputTranscripts, crate::execution_attempt::ExecutionAttemptError<String>> {
        self.finalize_owned_fastpq_source_inventory_with_pending(sources, pending)?;
        Ok(OutputTranscripts {
            map: std::mem::take(&mut self.fastpq_transcripts),
            owner: self
                .fastpq_source_inventory
                .as_ref()
                .and_then(|inventory| inventory.as_ref().ok().map(Arc::clone)),
        })
    }

    /// Install the exact map drained immediately after recorder synchronization.
    /// Scratch can be claimed only through this same quota and inventory owner.
    ///
    /// # Errors
    /// Returns the original setter's validation, encoding or wire-bound error.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::state) fn install_source_outputs<'block>(
        &self,
        proposal: OutputProposal<'block>,
        rows: Vec<ExecutionOutputV1>,
        fragments: u64,
        transcripts: OutputTranscripts,
        envelopes: Vec<AxtEnvelopeRecord>,
        policy: AxtPolicySnapshot,
        transitions: BTreeSet<DataSpaceId>,
        limits: &ExecutionOutputLimits,
        wire: Option<&[u8]>,
    ) -> Result<(&'block mut SignedBlock, Option<(u64, Hash)>), SetExecutionOutputsError> {
        let workers = self.state_ref.pipeline_parallelism().pool();
        let schedule = |job: &mut (dyn FnMut() + Send)| {
            if let Some(pool) = &workers {
                pool.install(job);
            }
        };
        let OutputTranscripts { map, owner } = transcripts;
        #[cfg(test)]
        let owner = tests::installation_owner(self, owner);
        let seal = self.fastpq_source_quota_seal.as_ref().filter(|seal| {
            matches!(
                self.execution_output_plan,
                Some(crate::state::output_capacity::ExecutionOutputPlanState::Sealing)
            ) && owner
                .as_ref()
                .is_some_and(|inventory| Arc::ptr_eq(&seal.inventory, inventory))
        });
        let Some((pool, seal)) = workers
            .as_deref()
            .filter(|pool| pool.current_num_threads() > 1)
            .zip(seal)
        else {
            return proposal.install(
                rows,
                fragments,
                map,
                envelopes,
                policy,
                transitions,
                limits,
                wire,
                schedule,
            );
        };
        let (block, identity, frames) = proposal.install_with_transcript_frames(
            rows,
            fragments,
            map,
            envelopes,
            policy,
            transitions,
            limits,
            wire,
            |tree, validate| {
                if let Some(validate) = validate {
                    pool.in_place_scope(|scope| {
                        scope.spawn(move |_| tree());
                        validate();
                    });
                } else {
                    schedule(tree);
                }
            },
            |hash, entries| {
                // Do not even initialize the scratch pool on a typed install.
                let budget = crate::state::CapturedExecWitness::bundle_staging_budget();
                prepare_during_hash(pool, hash, entries, budget)
            },
        )?;
        if let Some(frames) = frames.flatten()
            && let Ok(mut slot) = seal.transcript_frames.lock()
        {
            *slot = Some(frames);
        }
        Ok((block, identity))
    }
}

#[cfg(test)]
mod tests;
