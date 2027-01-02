//! Original native context and execution writes retained under their exact carrier.
//!
//! Records are untrusted projections. Only the native certificate and its mandatory R proof
//! authenticate them. The writer borrows the original sealed overlay, fills one prepaid
//! record, and retains that exact allocation through publication retries. Readers never
//! substitute current State or reconstruct missing historical values from a root.

pub(crate) mod fastpq_source;
mod packed;
pub(crate) mod prepared_intents;
#[cfg(test)]
pub(crate) mod process_crash;
mod read;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::ArchiveDirectory;
#[cfg(windows)]
use windows::{
    ArchiveFile, accept_existing, open_archive_directory_named, open_directory, open_named_record,
    publish_named_record, publish_stored, remove_matching_stage, verify_archive_directory,
};
#[cfg(not(windows))]
pub(crate) type ArchiveDirectory = File;
#[cfg(not(windows))]
type ArchiveFile = File;
#[cfg(test)]
pub(crate) use prepared_intents::test_helpers as prepared_intent_test_helpers;
pub use read::NativeContextRead;

use crate::{
    kura::Kura,
    state::{NativeExecutionProjectionV1, StateBlock, StateReadOnly, WorldReadOnly},
};
use iroha_allocation::{AllocationBudget, ChargedBuffer, ChargedBufferError, RetainedPayload};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    block::{
        BlockHeader, SignedBlock,
        consensus::{ExecKv, ExecWitness},
    },
    sumeragi_finality::CertifiedResultV1,
    sumeragi_lanes::SumeragiLaneState,
};

#[cfg(not(windows))]
use std::fs::File;
use std::{
    io::{self, Read, Seek, Write},
    num::NonZeroUsize,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

/// Original optional capture diagnostic retained without exposing a mutable witness.
/// No textual diagnostic grants retry permission; a diagnostic whose underlying
/// allocator owner was already erased remains terminal.
#[derive(Clone, Debug, thiserror::Error)]
#[error("original optional FASTPQ capture: {original:?}")]
pub struct FastpqCaptureFailure {
    original: crate::state::QuantityCaptureIssue,
}

/// Context projection capture, source custody or durable storage failure.
#[derive(Debug, thiserror::Error)]
pub enum NativeContextArchiveError {
    /// The proposed record is not the original sealed execution source.
    #[error("native context archive source: {0}")]
    Source(&'static str),
    /// The full canonical projection exceeds its independently configured finite limit.
    #[error("native context archive record exceeds {maximum} bytes (got {actual})")]
    Limit {
        /// Independently configured byte maximum.
        maximum: usize,
        /// Original canonical byte length.
        actual: usize,
    },
    /// Preserve the original pool's exact capacity or allocator refusal.
    #[error(transparent)]
    Allocation(#[from] ChargedBufferError),
    /// The optional execution tape failed under its original pool owner.
    /// A completed witness is immutable: only an independently authenticated
    /// replay can recapture it, never an archive retry or a replacement tape.
    #[error("original optional FASTPQ capture admission: {0}")]
    CaptureAdmission(iroha_allocation::AllocationRefusal),
    /// Original invariant/ownership diagnostic from the exact optional witness.
    #[error(transparent)]
    CaptureFailure(FastpqCaptureFailure),
    /// Original lane-state proof, retaining scratch custody or captured decoder provenance.
    #[error("native context archive proof: {0}")]
    Proof(#[from] iroha_data_model::sumeragi_finality::NativeLaneStateProofError),
    /// Canonical framing failed before any record could be published.
    #[error(transparent)]
    Codec(#[from] norito::Error),
    /// Durable publication or exact read failed.
    #[error(transparent)]
    Io(#[from] io::Error),
    /// Original bounded Kura artifact-store refusal for optional source transport.
    #[error(transparent)]
    Storage(#[from] crate::kura::Error),
}

impl NativeContextArchiveError {
    /// Whether the original pool, allocator or captured caller decoder may admit the unchanged retry.
    /// An archive buffer ceiling refusal may require local reconfiguration. The proof's original
    /// scratch hard ceiling, record byte limit, impossible demand, malformed layout and source
    /// mismatches require recovery. Encoder errors do not borrow a decoder scope.
    pub fn is_local_refusal(&self) -> bool {
        match self {
            Self::CaptureAdmission(iroha_allocation::AllocationRefusal::Capacity { .. })
            | Self::Allocation(
                ChargedBufferError::Admission(
                    iroha_allocation::AllocationRefusal::Capacity { .. }
                    | iroha_allocation::AllocationRefusal::ExceedsLimit { .. },
                )
                | ChargedBufferError::Allocator { .. },
            ) => true,
            Self::Proof(original) => original.is_local_refusal(),
            _ => false,
        }
    }
}

/// Borrow only the existing payload, without adding a field, frame, allocation or decoder.
struct LaneStateRef<'a>(&'a SumeragiLaneState);
impl norito::core::SerializePayload for LaneStateRef<'_> {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        norito::core::SerializePayload::serialize(self.0, writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        norito::core::SerializePayload::encoded_len_hint(self.0)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        norito::core::SerializePayload::encoded_len_exact(self.0)
    }
}

/// Stream the original owned write sequence without a clone or second graph.
struct OrdinaryWritesRef<'a>(&'a Vec<ExecKv>);
impl norito::core::SerializePayload for OrdinaryWritesRef<'_> {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        norito::core::SerializePayload::serialize(self.0, writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        norito::core::SerializePayload::encoded_len_hint(self.0)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        norito::core::SerializePayload::encoded_len_exact(self.0)
    }
}

struct CastingBindingsRef<'a>(
    &'a Vec<iroha_data_model::parliament_casting::ParliamentTimedOvnCastingContextBindingV1>,
);
impl norito::core::SerializePayload for CastingBindingsRef<'_> {
    fn serialize(&self, writer: &mut norito::core::Encoder<'_>) -> Result<(), norito::Error> {
        norito::core::SerializePayload::serialize(self.0, writer)
    }
    fn encoded_len_hint(&self) -> Option<usize> {
        norito::core::SerializePayload::encoded_len_hint(self.0)
    }
    fn encoded_len_exact(&self) -> Option<usize> {
        norito::core::SerializePayload::encoded_len_exact(self.0)
    }
}

#[derive(norito::Encode)]
struct Projection<'a> {
    carrier_height: u64,
    carrier_hash: HashOf<BlockHeader>,
    lanes: LaneStateRef<'a>,
    ordinary_writes: OrdinaryWritesRef<'a>,
    casting_bindings: CastingBindingsRef<'a>,
    sccp_delta: &'a [u8],
}
impl norito::NoritoSchema for Projection<'_> {
    fn nominal_name() -> String {
        <NativeExecutionProjectionV1 as norito::NoritoSchema>::nominal_name()
    }
    fn static_frame_name() -> Option<&'static str> {
        <NativeExecutionProjectionV1 as norito::NoritoSchema>::static_frame_name()
    }
}

/// One immutable record from the original overlay and retained native R.
/// No public constructor can assert this original-source relationship.
pub struct PreparedNativeContext {
    height: u64,
    carrier_hash: HashOf<BlockHeader>,
    bytes: ChargedBuffer<u8>,
    // The complete context stays owned if later intent admission refuses.
    prepared_intents: Option<ChargedBuffer<u8>>,
    intents_complete: bool,
    // Optional source tapes never grant completion by their presence or absence.
    fastpq_source: Option<ChargedBuffer<u8>>,
    fastpq_capture_complete: bool,
}
impl PreparedNativeContext {
    /// Exact original canonical projection; exposure grants no finality.
    pub fn canonical_bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }
    /// Original local intent bytes, pending missing outbound authority and native proof checking.
    /// This is not a submitted or completed relay.
    #[cfg(test)]
    pub(crate) fn prepared_intent_bytes(&self) -> Option<&[u8]> {
        self.prepared_intents.as_ref().map(ChargedBuffer::as_slice)
    }
    /// Height of the exact result-bearing carrier.
    pub const fn height(&self) -> u64 {
        self.height
    }
    /// Carrier identity which remains fixed across durable retries.
    pub const fn carrier_hash(&self) -> HashOf<BlockHeader> {
        self.carrier_hash
    }
}

/// Startup replay's coalesced directory barrier.
///
/// Startup replay republishes the record of every certified block Kura already holds. Those
/// records exist from forward execution, and rechecking each behind its own directory barrier
/// costs one device flush per block, serialized across every restarting node of a host.
/// Inside this scope an already published record is only rechecked; leaving the scope makes
/// all of them durable together. Nothing depends on one record's durability before then:
/// a crash repeats the same replay from the same certified blocks.
#[derive(Default)]
struct ReplayBarrier {
    // Startup replay owns the archive.
    open: AtomicBool,
    // A rechecked record awaits the barrier that closes the scope.
    owed: AtomicBool,
}

/// Mandatory per-Kura context projection archive. It is not finality authority.
pub struct NativeContextArchive {
    root: ArchiveDirectory,
    directory: ArchiveDirectory,
    budget: AllocationBudget,
    maximum: NonZeroUsize,
    writable: bool,
    namespace: &'static str,
    fastpq_maximum: Option<NonZeroUsize>,
    fastpq_replay_target: Option<u64>,
    replay_barrier: ReplayBarrier,
}
impl NativeContextArchive {
    /// Open the exact canonical Kura namespace using the original execution pool and finite limit.
    ///
    /// # Errors
    /// Directory identity/type, descriptor-relative filesystem support or I/O failures.
    pub fn open(
        kura: &Kura,
        budget: AllocationBudget,
        maximum: NonZeroUsize,
    ) -> Result<Self, NativeContextArchiveError> {
        let root = kura.native_context_archive_root()?;
        let directory = open_archive_directory(&root, true)?;
        Ok(Self {
            root,
            directory,
            budget,
            maximum,
            writable: true,
            namespace: "native-contexts",
            fastpq_maximum: Some(kura.fastpq_object_max_bytes()),
            fastpq_replay_target: None,
            replay_barrier: ReplayBarrier::default(),
        })
    }

    /// Select transport retention only for the exact isolated recovery target.
    /// Earlier canonical replay still computes every mandatory source commitment;
    /// its optional tapes are not stored in the bounded target outbox.
    pub(crate) fn retain_isolated_fastpq_target(
        &mut self,
        kura: &Kura,
        height: u64,
    ) -> Result<(), NativeContextArchiveError> {
        if !self.writable
            || !kura.is_temporary_staging()
            || height == 0
            || self.fastpq_replay_target.is_some()
        {
            return Err(NativeContextArchiveError::Source(
                "invalid isolated FASTPQ target",
            ));
        }
        self.recheck_namespace()?;
        self.fastpq_replay_target = Some(height);
        Ok(())
    }

    pub(crate) fn retains_isolated_fastpq_source(&self) -> bool {
        self.fastpq_replay_target.is_some()
    }

    /// Read an existing archive through the original Kura directory descriptor.
    /// Missing archives are errors: observation cannot create evidence or authorize writes.
    ///
    /// # Errors
    /// Missing, substituted or invalid directory, or unsupported descriptor-relative access.
    pub(crate) fn open_existing(
        kura: &Kura,
        budget: AllocationBudget,
        maximum: NonZeroUsize,
    ) -> Result<Self, NativeContextArchiveError> {
        let root = kura.native_context_archive_root()?;
        let directory = open_archive_directory(&root, false)?;
        Ok(Self {
            root,
            directory,
            budget,
            maximum,
            writable: false,
            namespace: "native-contexts",
            fastpq_maximum: None,
            fastpq_replay_target: None,
            replay_barrier: ReplayBarrier::default(),
        })
    }

    /// Acquire source transport in the sole Kura artifact namespace under its aggregate cap.
    /// The same descriptor/partial-read owner performs acquisition; it grants no source truth.
    pub(crate) fn open_existing_fastpq(
        kura: &Kura,
        budget: AllocationBudget,
    ) -> Result<Self, NativeContextArchiveError> {
        let root = kura.fastpq_source_archive_root()?;
        let namespace = Kura::fastpq_source_namespace();
        let directory = open_archive_directory_named(&root, namespace, false)?;
        Ok(Self {
            root,
            directory,
            budget,
            namespace,
            maximum: kura.fastpq_object_max_bytes(),
            writable: false,
            fastpq_maximum: None,
            fastpq_replay_target: None,
            replay_barrier: ReplayBarrier::default(),
        })
    }

    /// Open an existing archive under an independently retained original Kura root.
    /// This does not create directories or authorize publication. The returned record bytes
    /// still require complete native carrier and context-proof authentication by the caller.
    ///
    /// # Errors
    /// Missing or substituted directory, unsupported descriptor-relative access or I/O failure.
    pub fn open_read_only(
        store_root: &Path,
        budget: AllocationBudget,
        maximum: NonZeroUsize,
    ) -> Result<Self, NativeContextArchiveError> {
        let (root, directory) = open_directory(store_root, false)?;
        Ok(Self {
            root,
            directory,
            budget,
            maximum,
            writable: false,
            namespace: "native-contexts",
            fastpq_maximum: None,
            fastpq_replay_target: None,
            replay_barrier: ReplayBarrier::default(),
        })
    }

    /// Coalesce the directory barrier of every record startup replay finds already
    /// published, until [`Self::finish_startup_replay`]. A record replay has to write, repair
    /// or clean up keeps the barriers of ordinary publication.
    pub(crate) fn begin_startup_replay(&self) {
        self.replay_barrier.open.store(true, Ordering::Release);
    }

    /// Leave the startup replay scope, making every record it rechecked durable.
    ///
    /// # Errors
    /// The directory barrier failed, or the archive namespace was removed or substituted.
    pub(crate) fn finish_startup_replay(&self) -> Result<(), NativeContextArchiveError> {
        self.replay_barrier.open.store(false, Ordering::Release);
        if self.replay_barrier.owed.load(Ordering::Acquire) {
            #[cfg(unix)]
            self.directory.sync_all()?;
            self.replay_barrier.owed.store(false, Ordering::Release);
        }
        self.recheck_namespace()
    }

    /// Whether publication would only recheck `original`: its records are published under
    /// their canonical names, rebuild its exact bytes and left no stage behind.
    #[cfg(unix)]
    fn already_published(&self, original: &PreparedNativeContext) -> bool {
        let (height, hash) = (original.height, original.carrier_hash);
        published_record_matches(
            &self.directory,
            &RecordName::new(height, hash, false),
            &RecordName::new(height, hash, true),
            original.bytes.as_slice(),
        ) && original.prepared_intents.as_ref().is_none_or(|intents| {
            published_record_matches(
                &self.directory,
                &RecordName::intent(height, hash, false),
                &RecordName::intent(height, hash, true),
                intents.as_slice(),
            )
        })
    }

    /// Recheck that the original root still names this retained archive directory.
    /// Already acquired bytes remain separate untrusted values until certified proof checking;
    /// this method makes no claim that historical pathnames cannot subsequently be replaced.
    ///
    /// # Errors
    /// The archive namespace was removed or substituted after acquisition.
    pub fn recheck_namespace(&self) -> Result<(), NativeContextArchiveError> {
        verify_archive_directory(&self.root, self.namespace, &self.directory)?;
        Ok(())
    }

    /// Freeze complete values while their original execution overlay and retained R are owned.
    /// No decoded archive, current-head view or unverified root can provide this source.
    ///
    /// # Errors
    /// Foreign pool/source, proof mismatch, finite admission refusal or canonical codec failure.
    pub(crate) fn prepare(
        &self,
        overlay: &StateBlock<'_>,
        executed: &SignedBlock,
        result: &RetainedPayload<CertifiedResultV1>,
        witness: &ExecWitness,
    ) -> Result<PreparedNativeContext, NativeContextArchiveError> {
        self.recheck_namespace()?;
        if !self.writable
            || !result.belongs_to(&self.budget)
            || executed.header() != overlay._curr_block
            || result.get().commitment().height != executed.header().height().get()
            || result.get().commitment().schedule.current.network_id != *overlay.network_id()
        {
            return Err(NativeContextArchiveError::Source(
                "foreign original execution or pool",
            ));
        }
        if !result.get().commitment().native_lanes.verify(
            *overlay.network_id(),
            result.get().commitment().height,
            result.get().commitment().execution.ordinary_writes_root,
        ) {
            return Err(NativeContextArchiveError::Source(
                "lane-state path differs from original execution root",
            ));
        }
        // Recompute the mandatory path using charged scratch over borrowed writes.
        // Its root binds the complete ordered source without cloning that graph.
        let original_path =
            iroha_data_model::sumeragi_finality::NativeLaneStateProof::from_witness(
                witness,
                &self.budget,
            )
            .map_err(NativeContextArchiveError::Proof)?;
        if original_path != result.get().commitment().native_lanes {
            return Err(NativeContextArchiveError::Source(
                "original ordinary writes differ from native result",
            ));
        }
        let lanes = overlay.world().sumeragi_lanes();
        if !result
            .get()
            .commitment()
            .native_lanes
            .matches_state_encoding(
                *overlay.network_id(),
                result.get().commitment().height,
                lanes,
            )
            .map_err(|_| NativeContextArchiveError::Source("invalid complete native lane state"))?
        {
            return Err(NativeContextArchiveError::Source(
                "complete values differ from original R proof",
            ));
        }
        // Encode only the original overlay. The buffer and final archive frame are
        // admitted by this same original pool; no uncharged Vec clone is introduced.
        let sccp_delta = capture_sccp_delta(&overlay.world, &self.budget, self.maximum.get())?;
        crate::smartcontracts::isi::sccp::witness::require_exact_delta(
            executed.header().height().get(),
            sccp_delta.as_slice(),
            &witness.writes,
        )
        .map_err(|_| {
            NativeContextArchiveError::Source("SCCP delta differs from original witness")
        })?;
        let projection = Projection {
            carrier_height: result.get().commitment().height,
            carrier_hash: executed.hash(),
            lanes: LaneStateRef(lanes),
            ordinary_writes: OrdinaryWritesRef(&witness.writes),
            sccp_delta: sccp_delta.as_slice(),
            casting_bindings: CastingBindingsRef(
                overlay.captured_parliament_casting_bindings().ok_or(
                    NativeContextArchiveError::Source("original casting leaves are absent"),
                )?,
            ),
        };
        self.encode_projection(&projection)
    }

    fn encode_projection(
        &self,
        projection: &Projection<'_>,
    ) -> Result<PreparedNativeContext, NativeContextArchiveError> {
        let length = norito::canonical_frame_len(projection)?;
        if length > self.maximum.get() {
            return Err(NativeContextArchiveError::Limit {
                maximum: self.maximum.get(),
                actual: length,
            });
        }
        let bytes = encode_prepaid_record(projection, ChargedBuffer::new(length, &self.budget)?)?;
        Ok(PreparedNativeContext {
            height: projection.carrier_height,
            carrier_hash: projection.carrier_hash,
            bytes,
            prepared_intents: None,
            fastpq_source: None,
            fastpq_capture_complete: !projection.ordinary_writes.0.iter().any(|write|
                write.key.as_slice() == iroha_data_model::execution_witness::FASTPQ_ORDINARY_SOURCE_STATEMENTS_WITNESS_KEY_V1),
            intents_complete: !projection
                .ordinary_writes
                .0
                .iter()
                .any(|write| prepared_intents::is_relay_key_prefix(&write.key)),
        })
    }

    /// Durably publish or recheck the exact retained record. A failure leaves `original` intact.
    /// The caller must keep it in `PendingCommit` until publication and remaining notifications finish.
    ///
    /// # Errors
    /// Foreign backing, changed canonical record, or a write, promotion or sync failure.
    pub fn publish(
        &self,
        original: &PreparedNativeContext,
    ) -> Result<(), NativeContextArchiveError> {
        self.recheck_namespace()?;
        if !self.writable
            || !original.bytes.belongs_to(&self.budget)
            || original
                .prepared_intents
                .as_ref()
                .is_some_and(|intents| !intents.belongs_to(&self.budget))
        {
            return Err(NativeContextArchiveError::Source(
                "foreign archive backing pool",
            ));
        }
        if !original.intents_complete || !original.fastpq_capture_complete {
            return Err(NativeContextArchiveError::Source(
                "original intent capture is incomplete",
            ));
        }
        #[cfg(test)]
        process_crash::observe(
            &RecordName::new(original.height, original.carrier_hash, false),
            process_crash::Boundary::BeforeWrite,
        );
        #[cfg(test)]
        publication_test_hook::run()?;
        // Descriptor-relative rechecks exist on Unix; elsewhere replay publishes ordinarily.
        #[cfg(unix)]
        if self.replay_barrier.open.load(Ordering::Acquire) && self.already_published(original) {
            self.replay_barrier.owed.store(true, Ordering::Release);
            return self.recheck_namespace();
        }
        // A barrier on each staged file orders everything before it ahead of that file's name.
        // The names need none of their own: the flush that ends this commit, or the caller's,
        // makes all of them durable together.
        iroha_fs::durable_commit(
            || {
                iroha_fs::defer_syncs(|| {
                    publish_record(
                        &self.directory,
                        original.height,
                        original.carrier_hash,
                        original.bytes.as_slice(),
                    )?;
                    if let Some(intents) = &original.prepared_intents
                        && !cfg!(all(test, sumeragi_core_mutation = "HC183"))
                    {
                        publish_named_record(
                            &self.directory,
                            &RecordName::intent(original.height, original.carrier_hash, false),
                            &RecordName::intent(original.height, original.carrier_hash, true),
                            intents.as_slice(),
                        )?;
                    }
                    Ok(())
                })
            },
            |error| error,
        )?;
        self.recheck_namespace()?;
        Ok(())
    }

    /// Publish optional tape transport through Kura's aggregate artifact owner.
    /// Call only after mandatory context publication. Refusal leaves the native result
    /// unchanged and proof work unresolved; no caller may report artifact completion.
    pub(crate) fn publish_fastpq_source(
        &self,
        kura: &Kura,
        original: &PreparedNativeContext,
    ) -> Result<(), NativeContextArchiveError> {
        self.recheck_namespace()?;
        if !self.writable || !original.fastpq_capture_complete {
            return Err(NativeContextArchiveError::Source(
                "original FASTPQ capture is incomplete",
            ));
        }
        let Some(source) = &original.fastpq_source else {
            return Ok(());
        };
        if !source.belongs_to(&self.budget) {
            return Err(NativeContextArchiveError::Source(
                "foreign FASTPQ source backing",
            ));
        }
        let receipt = kura.persist_fastpq_source_record(
            original.height,
            original.carrier_hash,
            source.as_slice(),
        )?;
        self.recheck_namespace()?;
        // Hold the original durability acknowledgement across the archive fence.
        // This binds only these transport bytes; no reference or proof verdict is published.
        if !receipt.is_from(kura)
            || receipt.reference().digest() != *Hash::new(source.as_slice()).as_ref()
            || receipt.reference().byte_len() != source.as_slice().len() as u64
        {
            return Err(NativeContextArchiveError::Source(
                "source transport receipt differs from original bytes",
            ));
        }
        Ok(())
    }

    /// Retain this original namespace and an immutable carrier selection through acquisition.
    /// No read or allocation occurs before polling; acquired descriptors and partial byte owners
    /// survive every local refusal. The returned bytes still need native execution authentication.
    pub fn read_job(self, height: u64, carrier_hash: HashOf<BlockHeader>) -> NativeContextRead {
        NativeContextRead::new(self, height, carrier_hash)
    }

    // Byte acquisition only. The application reader must select the carrier from its
    // captured authenticated State history and validate every original intent coordinate.
    pub(crate) fn prepared_intent_read_job(
        self,
        height: u64,
        carrier_hash: HashOf<BlockHeader>,
    ) -> NativeContextRead {
        NativeContextRead::new_named(self, RecordName::intent(height, carrier_hash, false))
    }

    /// Read exact original canonical bytes for a separately selected carrier identity.
    /// The returned bytes are untrusted until `NativeExecutionEvidenceVerifier` consumes the
    /// full canonical carrier and checks `R.native_lanes`. A missing record fails closed.
    /// This one-shot convenience drops its read job on error; callers that retry must retain
    /// the owner returned by [`Self::read_job`] to keep the original descriptor and partial bytes.
    ///
    /// # Errors
    /// Missing/substituted record, finite byte limit, original-pool refusal or an incomplete read.
    pub fn read_exact(
        &self,
        height: u64,
        carrier_hash: HashOf<BlockHeader>,
    ) -> Result<ChargedBuffer<u8>, NativeContextArchiveError> {
        let mut read = read::RecordRead::new(height, carrier_hash);
        read::to_completion(|| read.poll(self))
    }
}

fn capture_sccp_delta(
    world: &crate::state::WorldBlock<'_>,
    budget: &AllocationBudget,
    maximum: usize,
) -> Result<ChargedBuffer<u8>, NativeContextArchiveError> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len())
                .ok_or(std::io::ErrorKind::InvalidData)?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut length = Count(0);
    world.write_sccp_execution_delta(&mut length)?;
    if length.0 > maximum {
        return Err(NativeContextArchiveError::Limit {
            maximum,
            actual: length.0,
        });
    }
    let mut bytes = ChargedBuffer::new(length.0, budget)?;
    world.write_sccp_execution_delta(&mut BufferWriter(&mut bytes))?;
    if bytes.as_slice().len() != length.0 {
        return Err(NativeContextArchiveError::Source(
            "SCCP delta changed during capture",
        ));
    }
    Ok(bytes)
}

/// Encode an immutable projection directly into its measured, admitted backing.
/// All three projections borrow only the original sealed values. Norito patches
/// nested lengths and checksums the finished payload, avoiding the non-seekable
/// writer's repeated traversals. No second frame or additional pool credit is
/// required. A metered operation retains every original writer charge.
fn encode_prepaid_record(
    projection: &impl norito::NoritoSerialize,
    mut bytes: ChargedBuffer<u8>,
) -> Result<ChargedBuffer<u8>, NativeContextArchiveError> {
    let length = bytes.capacity();
    if norito::core::unmetered_encode_root() {
        // Keep the exact backing and its charge together. Initialize in chunks
        // so the codec can safely backpatch even the widest child prefixes.
        const ZERO: [u8; 4096] = [0; 4096];
        while bytes.as_slice().len() < length {
            let remaining = length - bytes.as_slice().len();
            bytes.append(&ZERO[..remaining.min(ZERO.len())])?;
        }
        if let Ok(Some(used)) =
            norito::core::try_canonical_frame_into_scratch(projection, bytes.as_mut_slice())
            && used == length
        {
            return Ok(bytes);
        }
        // A scratch miss proves nothing. Reproduce the original writer's
        // error and ordering, discarding any partial payload first.
        bytes.truncate(0);
    }
    norito::core::write_canonical_to_writer(projection, &mut BufferWriter(&mut bytes))?;
    if bytes.as_slice().len() != length {
        return Err(norito::Error::LengthMismatch.into());
    }
    Ok(bytes)
}

struct BufferWriter<'a>(&'a mut ChargedBuffer<u8>);
impl Write for BufferWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.append(bytes)?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// Fixed filenames avoid a per-record String/Path allocation while retaining exact identity.
struct RecordName {
    bytes: [u8; 90],
    len: usize,
}
impl RecordName {
    fn new(height: u64, hash: HashOf<BlockHeader>, staged: bool) -> Self {
        Self::with_digest(height, hash.as_ref(), staged)
    }
    fn with_digest(height: u64, hash: &[u8; 32], staged: bool) -> Self {
        let mut out = Self::empty(staged);
        let start = out.len;
        let mut remaining = height;
        for offset in (0..20).rev() {
            out.bytes[start + offset] = b'0' + (remaining % 10) as u8;
            remaining /= 10;
        }
        out.len += 20;
        out.push(b"-");
        out.push_hex(hash);
        out.push(b".nrt");
        out
    }
    fn empty(staged: bool) -> Self {
        let mut out = Self {
            bytes: [0; 90],
            len: 0,
        };
        if staged {
            out.push(b".");
        }
        out
    }
    fn push(&mut self, bytes: &[u8]) {
        self.bytes[self.len..self.len + bytes.len()].copy_from_slice(bytes);
        self.len += bytes.len();
    }
    fn push_hex(&mut self, hash: &[u8; 32]) {
        const HEX: &[u8; 16] = b"0123456789abcdef";

        for byte in hash {
            self.push(&[HEX[usize::from(byte >> 4)], HEX[usize::from(byte & 15)]]);
        }
    }
    fn intent(height: u64, hash: HashOf<BlockHeader>, staged: bool) -> Self {
        let mut name = Self::new(height, hash, staged);
        let start = name.len - 4;
        name.bytes[start..name.len].copy_from_slice(b".ami");
        name
    }
    fn fastpq(height: u64, hash: HashOf<BlockHeader>, staged: bool) -> Self {
        let mut name = Self::new(height, hash, staged);
        let start = name.len - 4;
        name.bytes[start..name.len].copy_from_slice(b".fqs");
        name
    }
    /// The offline rewrite's temporary for a context record, which no node release opens.
    #[cfg(unix)]
    fn rewrite(height: u64, hash: &[u8; 32]) -> Self {
        let mut name = Self::with_digest(height, hash, true);
        let start = name.len - 4;
        name.bytes[start..name.len].copy_from_slice(b".rpk");
        name
    }
    /// A content-addressed piece shared by packed context records.
    fn shared(hash: &[u8; 32], staged: bool) -> Self {
        let mut out = Self::empty(staged);
        out.push(b"piece-");
        out.push_hex(hash);
        out.push(b".ncs");
        out
    }
    /// Whether this names a published context record, the only kind stored packed.
    fn is_context(&self) -> bool {
        self.bytes[0] != b'.' && self.bytes[..self.len].ends_with(b".nrt")
    }
    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len]).expect("fixed ASCII record identity")
    }
}

#[cfg(unix)]
fn open_directory(store_root: &Path, create: bool) -> io::Result<(File, File)> {
    use rustix::fs::{Mode, OFlags};
    let root = File::from(rustix::fs::open(
        store_root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let directory = open_archive_directory(&root, create)?;
    Ok((root, directory))
}
#[cfg(any(unix, windows))]
fn open_archive_directory(root: &ArchiveDirectory, create: bool) -> io::Result<ArchiveDirectory> {
    open_archive_directory_named(root, "native-contexts", create)
}
#[cfg(unix)]
fn open_archive_directory_named(root: &File, namespace: &str, create: bool) -> io::Result<File> {
    use rustix::fs::{AtFlags, Mode, OFlags};
    use std::os::unix::fs::MetadataExt as _;
    if create {
        match rustix::fs::mkdirat(root, namespace, Mode::RUSR | Mode::WUSR | Mode::XUSR) {
            Ok(()) => root.sync_all()?,
            Err(rustix::io::Errno::EXIST) => {}
            Err(error) => return Err(error.into()),
        }
    }
    let directory = File::from(rustix::fs::openat(
        root,
        namespace,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let entry = rustix::fs::statat(root, namespace, AtFlags::SYMLINK_NOFOLLOW)?;
    let actual = directory.metadata()?;
    if !actual.is_dir()
        || crate::kura::unix_device_identity(entry.st_dev) != actual.dev()
        || entry.st_ino != actual.ino()
    {
        return Err(io::Error::other(
            "native context directory identity changed",
        ));
    }
    Ok(directory)
}
#[cfg(any(unix, windows))]
fn verify_bytes(mut file: ArchiveFile, expected: &[u8]) -> io::Result<()> {
    if !file.metadata()?.is_file() || file.metadata()?.len() != expected.len() as u64 {
        return Err(io::Error::other(
            "native context record length or type differs",
        ));
    }
    verify_stream(&mut file, expected)
}
fn verify_stream(file: &mut impl Read, expected: &[u8]) -> io::Result<()> {
    let mut scratch = [0; 4096];
    let mut offset = 0;
    while offset < expected.len() {
        let count = (expected.len() - offset).min(scratch.len());
        file.read_exact(&mut scratch[..count])?;
        if scratch[..count] != expected[offset..offset + count] {
            return Err(io::Error::other("native context canonical record differs"));
        }
        offset += count;
    }
    if file.read(&mut scratch[..1])? != 0 {
        return Err(io::Error::other("native context canonical record grew"));
    }
    Ok(())
}
#[cfg(any(unix, windows))]
fn publish_record(
    directory: &ArchiveDirectory,
    height: u64,
    hash: HashOf<BlockHeader>,
    bytes: &[u8],
) -> io::Result<()> {
    let target = RecordName::new(height, hash, false);
    let staged = RecordName::new(height, hash, true);
    let layout = packed::Layout::of(bytes, height, hash.as_ref());
    if layout.is_inline() {
        return publish_named_record(directory, &target, &staged, bytes);
    }
    // An existing record of either form needs no pieces, unless a piece it references is missing.
    match open_named_record(directory, &target) {
        Ok(file) => match accept_existing(directory, file, &staged, bytes, true) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => return result,
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    for piece in packed::shared_pieces(bytes, layout) {
        publish_shared_piece(directory, piece)?;
    }
    // Every shared piece persists before a record can reference it: the barrier on the staged
    // record orders this sync before its name.
    sync_directory(directory)?;
    publish_stored(
        directory,
        &target,
        &staged,
        &packed::Stored::new(bytes, layout),
        bytes,
    )
}
#[cfg(unix)]
fn sync_directory(directory: &File) -> io::Result<()> {
    iroha_fs::sync_file(directory)
}
#[cfg(windows)]
fn sync_directory(directory: &ArchiveDirectory) -> io::Result<()> {
    directory.sync_all()
}
/// Publish a content-addressed piece, or recheck one that an earlier record already published.
#[cfg(any(unix, windows))]
fn publish_shared_piece(directory: &ArchiveDirectory, bytes: &[u8]) -> io::Result<()> {
    let (target, staged) = packed::piece_names(bytes);
    match open_named_record(directory, &target) {
        Ok(file) => {
            verify_bytes(file, bytes)?;
            remove_matching_stage(directory, &staged, bytes, false)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            publish_named_record(directory, &target, &staged, bytes)
        }
        Err(error) => Err(error),
    }
}

/// What [`pack_existing_records`] does to the context records of a store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackMode {
    /// Only measure what packing would recover.
    Measure,
    /// Rewrite canonical records in packed form.
    Pack,
    /// Rewrite packed records in canonical form, for a release that cannot read packed records.
    Unpack,
}

/// Records rewritten by [`pack_existing_records`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PackReport {
    /// Context records found.
    pub records: u64,
    /// Records stored packed after this run, or that would be after a measuring run.
    pub packed: u64,
    /// Canonical bytes of the records this run rewrote, or would rewrite.
    pub canonical_bytes: u64,
    /// Their packed bytes, excluding shared pieces.
    pub stored_bytes: u64,
}

/// Rewrite the context records of a stopped node's Kura store in packed or canonical form.
///
/// Releases before packed records existed wrote every record in canonical form, and those
/// records stay canonical until packed here. Shared pieces are durable before any record
/// references them, and each replacement is staged under a temporary name no node opens and
/// checked to rebuild the exact original before it is atomically renamed over that record. A
/// node's leftover stage of a record is removed once it is checked to rebuild the same original,
/// so a release without packed records never meets a packed stage. Unpacking removes the shared
/// pieces only after confirming no record is still packed. The Kura store lock is held
/// throughout, so a running node makes this fail instead of racing it.
///
/// # Errors
/// The store is locked or missing, or a record or stage cannot be read, verified, staged or
/// renamed.
#[cfg(unix)]
pub fn pack_existing_records(store_root: &Path, mode: PackMode) -> io::Result<PackReport> {
    let _lock = Kura::acquire_store_root_lock(store_root, false).map_err(io::Error::other)?;
    let (_root, directory) = open_directory(store_root, false)?;
    let mut report = PackReport::default();
    // List before rewriting: a renamed entry may otherwise be listed twice.
    let mut records = Vec::new();
    for entry in std::fs::read_dir(store_root.join("native-contexts"))? {
        if let Some(record) = entry?.file_name().to_str().and_then(parse_record_name) {
            records.push(record);
        }
    }
    for &(height, digest) in &records {
        report.records += 1;
        let staged = RecordName::with_digest(height, &digest, true);
        if mode != PackMode::Measure {
            remove_rewrite_temporary(&directory, height, &digest)?;
        }
        let mut file =
            open_named_record(&directory, &RecordName::with_digest(height, &digest, false))?;
        let length = file.metadata()?.len();
        // An offline rewrite owns no node allocation pool.
        let mut bytes = Vec::with_capacity(usize::try_from(length).map_err(io::Error::other)?);
        file.read_to_end(&mut bytes)?;
        if bytes.starts_with(&packed::MAGIC) {
            if mode != PackMode::Unpack {
                report.packed += 1;
                continue;
            }
            let canonical = packed::rebuild(&directory, &mut file)?;
            remove_matching_stage(&directory, &staged, &canonical, true)?;
            report.canonical_bytes += u64::try_from(canonical.len()).map_err(io::Error::other)?;
            report.stored_bytes += length;
            replace_record(&directory, height, &digest, &canonical[..], &canonical)?;
            continue;
        }
        if mode == PackMode::Unpack {
            remove_matching_stage(&directory, &staged, &bytes, true)?;
            continue;
        }
        let layout = packed::Layout::of(&bytes, height, &digest);
        if layout.is_inline() {
            continue;
        }
        let stored = packed::Stored::new(&bytes, layout);
        report.packed += 1;
        report.canonical_bytes += length;
        report.stored_bytes += u64::try_from(stored.len()).map_err(io::Error::other)?;
        if mode == PackMode::Measure {
            continue;
        }
        for piece in packed::shared_pieces(&bytes, layout) {
            publish_shared_piece(&directory, piece)?;
        }
        directory.sync_all()?;
        remove_matching_stage(&directory, &staged, &bytes, true)?;
        replace_record(&directory, height, &digest, &stored, &bytes)?;
    }
    if mode == PackMode::Unpack {
        for &(height, digest) in &records {
            let file =
                open_named_record(&directory, &RecordName::with_digest(height, &digest, false))?;
            let mut head = Vec::with_capacity(packed::MAGIC.len());
            file.take(packed::MAGIC.len() as u64)
                .read_to_end(&mut head)?;
            if head == packed::MAGIC {
                return Err(io::Error::other(
                    "a packed native context record remains; shared pieces are kept",
                ));
            }
        }
        for entry in std::fs::read_dir(store_root.join("native-contexts"))? {
            let name = entry?.file_name();
            if let Some(name) = name.to_str()
                && name
                    .trim_start_matches('.')
                    .strip_prefix("piece-")
                    .and_then(|piece| piece.strip_suffix(".ncs"))
                    .is_some_and(|hash| hash.len() == 64)
            {
                rustix::fs::unlinkat(&directory, name, rustix::fs::AtFlags::empty())?;
            }
        }
        directory.sync_all()?;
    }
    Ok(report)
}
/// Rewrite the context records of a stopped node's Kura store in packed or canonical form.
///
/// # Errors
/// Always: descriptor-relative archive access is required.
#[cfg(not(unix))]
pub fn pack_existing_records(_store_root: &Path, _mode: PackMode) -> io::Result<PackReport> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "descriptor-relative native context archive is required",
    ))
}
/// Atomically replace a published context record with another stored form of `original`.
/// The temporary has a name no node release opens, so an interrupted rewrite leaves nothing a
/// node would take for its own stage.
#[cfg(unix)]
fn replace_record(
    directory: &File,
    height: u64,
    digest: &[u8; 32],
    stored: &(impl packed::StoredContent + ?Sized),
    original: &[u8],
) -> io::Result<()> {
    use rustix::fs::{Mode, OFlags};
    let target = RecordName::with_digest(height, digest, false);
    let temporary = RecordName::rewrite(height, digest);
    let mut file = File::from(rustix::fs::openat(
        directory,
        temporary.as_str(),
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let mut replace = || {
        stored.write_to(&mut file)?;
        file.sync_all()?;
        file.rewind()?;
        packed::verify_original(directory, &mut file, original, true)?;
        verify_named_file(directory, temporary.as_str(), &file)?;
        rustix::fs::renameat(directory, temporary.as_str(), directory, target.as_str())?;
        directory.sync_all()
    };
    let replaced = replace();
    if replaced.is_err() {
        // A later run removes the temporary if this removal fails too.
        let _ = remove_rewrite_temporary(directory, height, digest);
    }
    replaced
}
/// Remove an interrupted rewrite's temporary; only the offline rewrite creates it.
#[cfg(unix)]
fn remove_rewrite_temporary(directory: &File, height: u64, digest: &[u8; 32]) -> io::Result<()> {
    let temporary = RecordName::rewrite(height, digest);
    match rustix::fs::unlinkat(directory, temporary.as_str(), rustix::fs::AtFlags::empty()) {
        Ok(()) | Err(rustix::io::Errno::NOENT) => Ok(()),
        Err(error) => Err(error.into()),
    }
}
/// Height and carrier digest named by a published context record.
#[cfg(unix)]
fn parse_record_name(name: &str) -> Option<(u64, [u8; 32])> {
    let (height, digest) = name.strip_suffix(".nrt")?.split_once('-')?;
    let height = height.parse().ok()?;
    let mut bytes = [0; 32];
    hex::decode_to_slice(digest, &mut bytes).ok()?;
    // Only the exact spelling the archive writes names a record.
    (RecordName::with_digest(height, &bytes, false).as_str() == name).then_some((height, bytes))
}
#[cfg(unix)]
fn open_named_record(directory: &File, name: &RecordName) -> io::Result<File> {
    use rustix::fs::{Mode, OFlags};
    let file = File::from(rustix::fs::openat(
        directory,
        name.as_str(),
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("native context record is not a file"));
    }
    Ok(file)
}
#[cfg(unix)]
fn publish_named_record(
    directory: &File,
    target: &RecordName,
    staged: &RecordName,
    bytes: &[u8],
) -> io::Result<()> {
    publish_stored(directory, target, staged, bytes, bytes)
}
/// Whether `target` is published, rebuilds exactly `original` and has no leftover stage.
/// Every other finding, an unreadable entry included, is left to ordinary publication.
#[cfg(unix)]
fn published_record_matches(
    directory: &File,
    target: &RecordName,
    staged: &RecordName,
    original: &[u8],
) -> bool {
    let stage_absent = matches!(
        open_named_record(directory, staged),
        Err(error) if error.kind() == io::ErrorKind::NotFound
    );
    stage_absent
        && open_named_record(directory, target)
            .and_then(|mut file| {
                packed::verify_original(directory, &mut file, original, target.is_context())
            })
            .is_ok()
}
/// Recheck a record already published under its name, and drop its matching leftover stage.
/// A context record may exist in either stored form, written by an earlier release or before an
/// interruption; either form must rebuild the exact original.
#[cfg(unix)]
fn accept_existing(
    directory: &File,
    mut file: File,
    staged: &RecordName,
    original: &[u8],
    context: bool,
) -> io::Result<()> {
    packed::verify_original(directory, &mut file, original, context)?;
    iroha_fs::sync_file(directory)?;
    remove_matching_stage(directory, staged, original, context)
}
/// Publish `stored`, the stored form of `original`, under `target`.
#[cfg(unix)]
fn publish_stored(
    directory: &File,
    target: &RecordName,
    staged: &RecordName,
    stored: &(impl packed::StoredContent + ?Sized),
    original: &[u8],
) -> io::Result<()> {
    use rustix::fs::{Mode, OFlags};
    use std::os::unix::fs::MetadataExt as _;
    let context = target.is_context();
    match open_named_record(directory, target) {
        Ok(file) => return accept_existing(directory, file, staged, original, context),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let mut file = File::from(rustix::fs::openat(
        directory,
        staged.as_str(),
        OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err(io::Error::other("native context stage has foreign links"));
    }
    // Only this unlinked stage may be rewritten after interruption. Its authoritative
    // original bytes remain held by PendingCommit or exact certified execution replay.
    // A newly opened descriptor starts at byte zero. Only an interrupted
    // nonempty stage needs truncation before the complete rewrite.
    if metadata.len() != 0 {
        file.set_len(0)?;
    }
    stored.write_to(&mut file)?;
    if file.metadata()?.len() != stored.len() as u64 {
        return Err(io::Error::other("native context stored length differs"));
    }
    // The directory sync after the rename makes the contents and the name durable together.
    iroha_fs::sync_file_before_rename(&file)?;
    #[cfg(test)]
    process_crash::observe(target, process_crash::Boundary::StageSynced);
    // The path must still name the original open descriptor before publication.
    verify_named_file(directory, staged.as_str(), &file)?;
    // Where supported, one exclusive rename both publishes the synced inode
    // and retires its private name. One directory barrier covers both changes.
    #[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
    let promotion = rustix::fs::renameat_with(
        directory,
        staged.as_str(),
        directory,
        target.as_str(),
        rustix::fs::RenameFlags::NOREPLACE,
    )
    .map(|()| true);
    #[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
    let promotion = rustix::fs::linkat(
        directory,
        staged.as_str(),
        directory,
        target.as_str(),
        rustix::fs::AtFlags::empty(),
    )
    .map(|()| false);
    let stage_retired = match promotion {
        Ok(retired) => {
            verify_named_file(directory, target.as_str(), &file)?;
            if retired && file.metadata()?.nlink() != 1 {
                return Err(io::Error::other(
                    "promoted native context has foreign links",
                ));
            }
            stored.verify(&mut open_named_record(directory, target)?)?;
            retired
        }
        Err(rustix::io::Errno::EXIST) => {
            packed::verify_original(
                directory,
                &mut open_named_record(directory, target)?,
                original,
                context,
            )?;
            false
        }
        Err(error) => return Err(error.into()),
    };
    iroha_fs::sync_file(directory)?;
    #[cfg(test)]
    process_crash::observe(target, process_crash::Boundary::CanonicalSynced);
    if !stage_retired {
        remove_matching_stage(directory, staged, original, context)?;
    }
    #[cfg(test)]
    process_crash::observe(target, process_crash::Boundary::Complete);
    Ok(())
}
#[cfg(unix)]
fn verify_named_file(directory: &File, name: &str, file: &File) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt as _;
    let named = rustix::fs::statat(directory, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)?;
    let opened = file.metadata()?;
    if crate::kura::unix_device_identity(named.st_dev) != opened.dev()
        || named.st_ino != opened.ino()
    {
        return Err(io::Error::other("native context record identity changed"));
    }
    Ok(())
}
#[cfg(unix)]
fn verify_archive_directory(
    root: &ArchiveDirectory,
    namespace: &str,
    directory: &ArchiveDirectory,
) -> io::Result<()> {
    verify_named_file(root, namespace, directory)
}
#[cfg(unix)]
fn remove_matching_stage(
    directory: &File,
    staged: &RecordName,
    original: &[u8],
    context: bool,
) -> io::Result<()> {
    use rustix::fs::{AtFlags, Mode, OFlags};
    let name = staged.as_str();
    let mut file = match rustix::fs::openat(
        directory,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(file) => File::from(file),
        Err(rustix::io::Errno::NOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    packed::verify_original(directory, &mut file, original, context)?;
    verify_named_file(directory, name, &file)?;
    rustix::fs::unlinkat(directory, name, AtFlags::empty())?;
    iroha_fs::sync_file(directory)
}
#[cfg(not(any(unix, windows)))]
fn open_directory(_store_root: &Path, _create: bool) -> io::Result<(File, File)> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "descriptor-relative native context archive is required",
    ))
}
#[cfg(not(any(unix, windows)))]
fn open_archive_directory(_root: &File, _create: bool) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "descriptor-relative native context archive is required",
    ))
}
#[cfg(not(any(unix, windows)))]
fn open_archive_directory_named(_root: &File, _namespace: &str, _create: bool) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "descriptor-relative native context archive is required",
    ))
}
#[cfg(not(any(unix, windows)))]
fn verify_archive_directory(_directory: &File, _name: &str, _file: &File) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "descriptor-relative native context archive is required",
    ))
}
#[cfg(not(any(unix, windows)))]
fn open_named_record(_directory: &File, _name: &RecordName) -> io::Result<File> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "descriptor-relative native context archive is required",
    ))
}
#[cfg(not(any(unix, windows)))]
fn publish_record(
    _directory: &File,
    _height: u64,
    _hash: HashOf<BlockHeader>,
    _bytes: &[u8],
) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "descriptor-relative native context archive is required",
    ))
}

#[cfg(not(any(unix, windows)))]
fn publish_named_record(
    _directory: &File,
    _target: &RecordName,
    _staged: &RecordName,
    _bytes: &[u8],
) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "descriptor-relative native context archive is required",
    ))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) mod publication_test_hook;
