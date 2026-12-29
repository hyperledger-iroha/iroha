//! Offline completion of one seat's stopped store after the original Taira network's cut.
//!
//! A is the last block of the predecessor release. The four validators make A+1 and A+2 in a
//! separate run. The steps, in this order:
//!
//! 1. [`append_cut_blocks`] adds exactly these two blocks to the seat's own store.
//! 2. [`write_cut_context`] (step 1b) adds the execution record of A+1, which a restore reads.
//! 3. [`write_cut_boundary`] (step 2) writes the encoding pins that a strict start reads.
//! 4. [`crate::snapshot::taira_cut_write`] (step 3) writes the snapshot at A+1.
//!
//! [`check_archived_contexts`] needs neither the run nor its signed facts. It can check a private
//! copy of a seat's store long before the old release stops.
//!
//! Every step runs on a stopped store, under the same lock as a node. It can be repeated after a
//! crash at any point: the commit marker moves from A to A+2 in one rename, so the store ends
//! either at A or at A+2. A step never replaces a published block, and it refuses bytes after
//! the last block that it would not have written itself. Nothing here reads a key or signs.
//! A refused step can leave the empty lock file `.kura.lock`, as every start of a node does.
//!
//! No node code calls this module and it gives no node a way to start at A, so it needs no
//! build feature.

mod context;

pub(crate) use context::CertifiedContext;
pub use context::{check_archived_contexts, write_cut_context};

use super::{BlockIndex, BlockStore, BlockStoreCommitMarker, FileWrap, Kura, TairaArchiveV1};
use crate::{
    execution_attempt::ExecutionAttemptError,
    state::{
        native_execution_tip::{advance_taira_current, taira_proof_error},
        upgrade_checkpoint::UpgradeCheckpointV1,
    },
    sumeragi::finality::pq::archive::PqArchivedDecisionV1,
};
use iroha_allocation::AllocationBudget;
use iroha_crypto::{Hash, HashOf, PublicKey};
use iroha_data_model::{
    NetworkId,
    block::{BlockHeader, SignedBlock, decode_framed_signed_block},
    sumeragi_finality::{
        FinalityReadError, SumeragiFinalityProof,
        pq::{TAIRA_CHAIN_ID_V1, TAIRA_NETWORK_ID_V1},
        result_of_preimage,
        taira_history::{
            TairaEncodingBoundaryV1, TairaHistoryV1, TairaOriginV1, TairaSourceAnchorV1,
            migration::{MigrationError, TairaMigrationCertificateV1, TairaMigrationEvidenceV1},
            same_archived_execution,
        },
    },
};
use iroha_fs::{PrivateDirectory, PublishMode};
use std::{
    io::{ErrorKind, Read as _, Seek as _, SeekFrom},
    num::NonZeroUsize,
    path::Path,
};

/// Name that `TairaArchiveV1::read_boundary` reads. A test ties the two together.
const ENCODING_PINS: &str = "taira-encoding.norito";
const ENCODING_PINS_MAX_BYTES: usize = 1024;
/// Names and limits with which `Commission::read` opens the signed facts of a seat.
const EVIDENCE: (&str, usize) = ("taira-migration-evidence.norito", 2048);
const CERTIFICATE: (&str, usize) = ("taira-migration-certificate.norito", 8192);
const STAGED_HISTORY: &str = "taira-history";
const COMPARE_BYTES: usize = 64 * 1024;

/// The two new blocks as the validators signed them after the run (operation 4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TairaCutFacts {
    /// Ledger hash of A+1.
    pub first: HashOf<BlockHeader>,
    /// Certified execution result of A+1.
    pub first_result: [u8; 32],
    /// Ledger hash of A+2.
    pub second: HashOf<BlockHeader>,
    /// Certified execution result of A+2.
    pub second_result: [u8; 32],
}

/// The original history of a seat, from the signed genesis to one archived height. The pins come
/// from the seat's own configuration, never from the directory.
#[derive(Clone, Copy)]
pub struct TairaArchiveInputs<'a> {
    /// Original network.
    pub network: NetworkId,
    /// Original chain name.
    pub chain: &'a str,
    /// Key that signed the original genesis.
    pub authority: &'a PublicKey,
    /// Configured foundation checkpoint F.
    pub checkpoint: UpgradeCheckpointV1,
    /// Height of A. A check before the cut can name any archived height above F.
    pub last_archived: u64,
    /// The seat's private `pq-finality` directory. It holds `taira-history`, one original proof
    /// for each height from 1 to A.
    pub archive: &'a PrivateDirectory,
}

/// Everything that [`VerifiedTairaCut::verify`] compares.
pub struct TairaCutInputs<'a> {
    /// The history up to A. Its directory also holds the installed files of `evidence` and
    /// `certificate`, and it receives the boundary file.
    pub archived: TairaArchiveInputs<'a>,
    /// Private directory with the certified decisions A+1 and A+2 of the run. Their frames are
    /// the bytes that the store receives.
    pub current: &'a PrivateDirectory,
    /// The seat's own evidence of operation 4. It names A+2 and the SHA-256 of A+1's record.
    pub evidence: TairaMigrationEvidenceV1,
    /// Certificate of operation 4 with all four signatures. It names A+1 and the evidence.
    pub certificate: &'a [u8],
}

/// A+1 and A+2, verified from the signed genesis and equal to the signed facts.
///
/// The steps accept only this type.
pub struct VerifiedTairaCut {
    boundary: TairaEncodingBoundaryV1,
    facts: TairaCutFacts,
    root: PrivateDirectory,
    staged: PrivateDirectory,
    // Heights 1 to A+2.
    hashes: Vec<HashOf<BlockHeader>>,
    blocks: [SignedBlock; 2],
    frames: [Vec<u8>; 2],
    // What A+1's certified result fixes for its record, and the signed SHA-256 of the record.
    first_context: CertifiedContext,
    record_sha256: [u8; 32],
}

/// The verified original history from the signed genesis to A.
struct ArchivedHistory {
    root: PrivateDirectory,
    staged: PrivateDirectory,
    // Heights 1 to A.
    hashes: Vec<HashOf<BlockHeader>>,
    contexts: Vec<CertifiedContext>,
    // The walk at A-1 and at A.
    before_last: TairaHistoryV1,
    walk: TairaHistoryV1,
    last: SumeragiFinalityProof,
    anchor: TairaSourceAnchorV1,
}

/// Two certified blocks after A that are not yet compared with any signed fact.
struct Candidate {
    cut: VerifiedTairaCut,
    before_last: TairaHistoryV1,
    last: SumeragiFinalityProof,
    current: [SumeragiFinalityProof; 2],
}

/// Where a stopped store ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TairaStoreTail {
    /// At A. Unpublished bytes of an interrupted append can follow.
    Archived,
    /// At A+2, with exactly the verified A+1 and A+2.
    Complete,
}

/// What one step did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TairaCutStep {
    /// The step wrote its result.
    Written,
    /// The same result was already there. Nothing was changed.
    AlreadyPresent,
}

/// Refusal of an offline step. A refused step publishes nothing.
#[derive(Debug, thiserror::Error)]
pub enum TairaAppendError {
    /// Another network, or an input directory that cannot be used.
    #[error("Taira cut input: {0}")]
    Input(String),
    /// A decision that the walk from genesis does not certify.
    #[error("Taira history at height {height}: {reason}")]
    History {
        /// Refused height.
        height: u64,
        /// Original refusal.
        reason: String,
    },
    /// Memory, a buffer limit or another resource of this machine did not suffice. This says
    /// nothing about the block. The call can be repeated.
    #[error("local resources did not suffice at height {height}, repeat the call: {reason}")]
    Local {
        /// Height that was being read.
        height: u64,
        /// Original refusal.
        reason: String,
    },
    /// The native-context record is absent, or it is not the one that its block certified.
    #[error("native-context record at height {height}: {reason}")]
    Context {
        /// Refused height.
        height: u64,
        /// Original refusal.
        reason: String,
    },
    /// Operation 4 does not cover this cut.
    #[error("signed facts of the cut: {0}")]
    Certificate(#[source] MigrationError),
    /// The block is not the one that the validators signed.
    #[error("block {height} differs from the signed facts of the cut")]
    Facts {
        /// Refused height.
        height: u64,
    },
    /// The store ends neither at A nor at A+2.
    #[error("seat store ends at height {found}, but the cut is after height {archived}")]
    Height {
        /// Published height of the store.
        found: u64,
        /// Height of A.
        archived: u64,
    },
    /// The store holds another block, or another frame of the same block.
    #[error("seat store holds other bytes at height {height}")]
    Block {
        /// First height that differs.
        height: u64,
    },
    /// The store is in a state that these steps do not repair.
    #[error("seat store: {0}")]
    Store(&'static str),
    /// Original storage refusal.
    #[error("seat store: {0}")]
    Kura(#[source] Box<super::Error>),
    /// The boundary file is absent, differs or cannot be written.
    #[error("Taira boundary file: {0}")]
    Boundary(String),
}

impl From<super::Error> for TairaAppendError {
    fn from(error: super::Error) -> Self {
        Self::Kura(Box::new(error))
    }
}

type Result<T, E = TairaAppendError> = std::result::Result<T, E>;

fn input(error: impl core::fmt::Display) -> TairaAppendError {
    TairaAppendError::Input(error.to_string())
}

fn history(height: u64) -> impl Fn(String) -> TairaAppendError {
    move |reason| TairaAppendError::History { height, reason }
}

/// Keep a refusal of this machine apart from a finding about the history.
fn attempt<E: core::fmt::Display>(
    height: u64,
) -> impl Fn(ExecutionAttemptError<E>) -> TairaAppendError {
    move |error| match error {
        ExecutionAttemptError::Rejected(error) => history(height)(error.to_string()),
        ExecutionAttemptError::Deferred(reason) => TairaAppendError::Local {
            height,
            reason: reason.to_string(),
        },
    }
}

fn finality(height: u64) -> impl Fn(FinalityReadError) -> TairaAppendError {
    move |error| attempt(height)(taira_proof_error(error))
}

fn read_proof(directory: &PrivateDirectory, height: u64) -> Result<SumeragiFinalityProof> {
    PqArchivedDecisionV1::read_staged_taira(directory, height).map_err(attempt(height))
}

/// Decode one decision of the run. Its frame must be canonical, because the store writes the
/// encoding of the decoded block and later comparisons are made against the frame.
fn decode_new_block(proof: &SumeragiFinalityProof) -> Result<SignedBlock> {
    let refuse = history(proof.height());
    let block =
        decode_framed_signed_block(&proof.block_wire).map_err(|error| refuse(error.to_string()))?;
    if block.header() != proof.block_header
        || block.encode_wire().map_err(|e| refuse(e.to_string()))? != proof.block_wire
    {
        return Err(refuse("block frame is not canonical".into()));
    }
    Ok(block)
}

fn check_complete(directory: &PrivateDirectory) -> Result<()> {
    if directory
        .read_optional("INCOMPLETE", 1)
        .map_err(input)?
        .is_some()
    {
        return Err(input("a directory of decisions is incomplete"));
    }
    Ok(())
}

impl ArchivedHistory {
    /// Walk the original history from the signed genesis to A.
    fn walk(inputs: &TairaArchiveInputs<'_>) -> Result<Self> {
        let TairaArchiveInputs {
            network,
            chain,
            authority,
            checkpoint,
            last_archived: archived,
            archive,
        } = *inputs;
        if network.as_bytes() != &TAIRA_NETWORK_ID_V1 || chain != TAIRA_CHAIN_ID_V1 {
            return Err(input("another network"));
        }
        if checkpoint.height < 2 || checkpoint.height >= archived {
            return Err(input("the foundation checkpoint is not below the cut"));
        }
        let root = archive.retain().map_err(input)?;
        let staged = root.open_child(STAGED_HISTORY).map_err(input)?;
        check_complete(&staged)?;

        let genesis = read_proof(&staged, 1)?;
        let origin = TairaOriginV1::authenticate(&genesis).map_err(finality(1))?;
        if origin.authority() != authority
            || genesis.block_header.hash() != network.into_genesis_hash()
        {
            return Err(input("genesis differs from the configured trust anchor"));
        }
        let mut hashes = vec![genesis.block_header.hash()];
        let mut contexts = vec![CertifiedContext::of(
            network,
            1,
            hashes[0],
            origin.commitment(),
        )];
        let mut walk = origin.into_history();
        for height in 2..archived {
            let proof = read_proof(&staged, height)?;
            let result = walk
                .advance_with_commitment(&proof)
                .map_err(finality(height))?;
            let hash = proof.block_header.hash();
            if height == checkpoint.height && hash != checkpoint.block_hash {
                return Err(history(height)("foundation block differs".into()));
            }
            hashes.push(hash);
            contexts.push(CertifiedContext::of(network, height, hash, &result));
        }
        let before_last = walk.clone();
        let last = read_proof(&staged, archived)?;
        let anchor = walk
            .advance_with_source_anchor(&last)
            .map_err(finality(archived))?;
        hashes.push(anchor.block_hash());
        contexts.push(CertifiedContext::of(
            network,
            archived,
            anchor.block_hash(),
            anchor.commitment(),
        ));
        Ok(Self {
            root,
            staged,
            hashes,
            contexts,
            before_last,
            walk,
            last,
            anchor,
        })
    }
}

impl Candidate {
    /// Walk the original history to A, then verify A+1 and A+2 with the committees that their
    /// predecessors certified.
    fn walk(inputs: &TairaCutInputs<'_>) -> Result<Self> {
        let TairaArchiveInputs {
            network,
            checkpoint,
            last_archived: archived,
            ..
        } = inputs.archived;
        let (Some(first_height), Some(second_height)) =
            (archived.checked_add(1), archived.checked_add(2))
        else {
            return Err(input("invalid last archived height"));
        };
        let current = inputs.current;
        check_complete(current)?;
        let ArchivedHistory {
            root,
            staged,
            mut hashes,
            before_last,
            mut walk,
            last,
            anchor,
            ..
        } = ArchivedHistory::walk(&inputs.archived)?;
        if staged.identity().map_err(input)? == current.identity().map_err(input)? {
            return Err(input("old and new decisions share one directory"));
        }

        let current = [
            read_proof(current, first_height)?,
            read_proof(current, second_height)?,
        ];
        let blocks = [
            decode_new_block(&current[0])?,
            decode_new_block(&current[1])?,
        ];
        let refuse = history(first_height);
        // Only a candidate. `advance_taira_current` compares it with the certified result.
        let result = blocks[0]
            .commit_certificate()
            .and_then(|certificate| result_of_preimage(certificate.result_preimage()))
            .ok_or_else(|| refuse("missing certified result".into()))?;
        let boundary = TairaEncodingBoundaryV1 {
            network,
            foundation_height: checkpoint.height,
            foundation_block: checkpoint.block_hash,
            last_archived: archived,
            archived_block: anchor.block_hash(),
            archived_result: anchor.result(),
            current_block: blocks[0].hash(),
            current_result: result.0,
        };
        let one = advance_taira_current(&mut walk, &boundary, &blocks[0])
            .map_err(attempt(first_height))?;
        let refuse = history(second_height);
        let two = advance_taira_current(&mut walk, &boundary, &blocks[1])
            .map_err(attempt(second_height))?;
        two.verify_immediate_global_successor_of(&one, network, TAIRA_CHAIN_ID_V1)
            .map_err(|error| refuse(error.to_string()))?;
        let facts = TairaCutFacts {
            first: one.header().hash(),
            first_result: one.result().0,
            second: two.header().hash(),
            second_result: two.result().0,
        };
        let first_context =
            CertifiedContext::of(network, first_height, facts.first, one.commitment());
        hashes.extend([facts.first, facts.second]);
        boundary
            .check_prefix(&hashes)
            .map_err(|error| refuse(error.to_string()))?;
        Ok(Self {
            cut: VerifiedTairaCut {
                boundary,
                facts,
                root,
                staged,
                hashes,
                blocks,
                frames: [current[0].block_wire.clone(), current[1].block_wire.clone()],
                first_context,
                // `verify` releases the cut only after the certificate has covered it.
                record_sha256: inputs.evidence.target_context,
            },
            before_last,
            last,
            current,
        })
    }

    /// Release the cut only for exactly the two signed blocks.
    fn admit(self, signed: TairaCutFacts) -> Result<VerifiedTairaCut> {
        let facts = self.cut.facts;
        let archived = self.cut.boundary.last_archived;
        if (facts.first, facts.first_result) != (signed.first, signed.first_result) {
            return Err(TairaAppendError::Facts {
                height: archived.saturating_add(1),
            });
        }
        if (facts.second, facts.second_result) != (signed.second, signed.second_result) {
            return Err(TairaAppendError::Facts {
                height: archived.saturating_add(2),
            });
        }
        Ok(self.cut)
    }
}

impl VerifiedTairaCut {
    /// Verify A+1 and A+2 from the signed genesis and compare them with operation 4.
    ///
    /// The four signatures are checked against the committee that finalized A. They cover the
    /// hash and result of A+1, and through the evidence the hash and result of A+2 and the
    /// SHA-256 of A+1's record, which the later steps require. A start reads the evidence and the
    /// certificate from the seat's own directory, so both files must already be there with
    /// exactly the given content.
    ///
    /// # Errors
    /// Refuses another network, genesis key or foundation, an incomplete archive, a decision
    /// that the walk does not certify, a noncanonical frame, a seat without the installed signed
    /// facts, a certificate that does not cover this cut and any block other than the signed
    /// ones.
    pub fn verify(inputs: &TairaCutInputs<'_>) -> Result<Self> {
        let candidate = Candidate::walk(inputs)?;
        let evidence = inputs.evidence;
        let facts = candidate.cut.facts;
        // Named first, so that the A+2 of another run is reported as such.
        evidence
            .check_successor(facts.second, facts.second_result)
            .map_err(|_| TairaAppendError::Facts {
                height: candidate.cut.complete(),
            })?;
        let statement = norito::encode_canonical(&evidence).map_err(input)?;
        for ((name, limit), expected) in [
            (EVIDENCE, statement.as_slice()),
            (CERTIFICATE, inputs.certificate),
        ] {
            let installed = candidate
                .cut
                .root
                .read_optional(name, limit)
                .map_err(input)?;
            if installed.is_none_or(|found| found.as_slice() != expected) {
                return Err(input(format!("{name} of this seat is absent or differs")));
            }
        }
        let signed = TairaMigrationCertificateV1::verify_handoff(
            inputs.certificate,
            &candidate.before_last,
            &candidate.last,
            &candidate.current[0],
            &candidate.current[1],
            evidence,
        )
        .map_err(TairaAppendError::Certificate)?;
        if signed != candidate.cut.boundary {
            return Err(input(
                "the configured foundation differs from the signed one",
            ));
        }
        candidate.admit(TairaCutFacts {
            first: signed.current_block,
            first_result: signed.current_result,
            second: evidence.successor_block,
            second_result: evidence.successor_result,
        })
    }

    /// The same verification with `signed` in place of the certificate of operation 4.
    ///
    /// No test has the keys of the real committee, so no test can make that certificate. Every
    /// other check is the one of [`Self::verify`]. This does not exist in a release build.
    #[cfg(test)]
    pub(crate) fn verify_with_facts_for_tests(
        inputs: &TairaCutInputs<'_>,
        signed: TairaCutFacts,
    ) -> Result<Self> {
        Candidate::walk(inputs)?.admit(signed)
    }

    /// Encoding pins of this cut, as [`write_cut_boundary`] writes them.
    #[must_use]
    pub fn boundary(&self) -> &TairaEncodingBoundaryV1 {
        &self.boundary
    }

    /// Signed facts that both blocks matched.
    #[must_use]
    pub fn facts(&self) -> TairaCutFacts {
        self.facts
    }

    /// Ledger hashes of heights 1 to A+2.
    pub(crate) fn hashes(&self) -> &[HashOf<BlockHeader>] {
        &self.hashes
    }

    fn marker(&self) -> BlockStoreCommitMarker {
        BlockStoreCommitMarker::new(self.complete(), Some(self.facts.second))
    }

    fn complete(&self) -> u64 {
        // `verify` checked the addition.
        self.boundary.last_archived.saturating_add(2)
    }
}

impl core::fmt::Debug for VerifiedTairaCut {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VerifiedTairaCut")
            .field("boundary", &self.boundary)
            .field("facts", &self.facts)
            .finish_non_exhaustive()
    }
}

/// The canonical block files of a stopped store. The lock outlives the open files.
struct StoppedStore {
    store: BlockStore,
    _lock: Option<std::fs::File>,
}

impl StoppedStore {
    fn open(store_root: &Path) -> Result<Self> {
        let lock = Kura::acquire_store_root_lock(store_root, true)?;
        Ok(Self {
            store: BlockStore::new(Kura::canonical_storage_path(store_root)),
            _lock: Some(lock),
        })
    }

    /// Open without creating anything. A store that was copied has no lock file.
    fn open_read_only(store_root: &Path) -> Result<Self> {
        let lock = match Kura::acquire_store_root_lock(store_root, false) {
            Ok(lock) => Some(lock),
            Err(super::Error::IO(error, _)) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        Ok(Self {
            store: BlockStore::open_read_only(Kura::canonical_storage_path(store_root))?,
            _lock: lock,
        })
    }

    /// Classify the end of the store and compare everything that is published or that follows
    /// the last published block. Changes no file.
    fn tail(&mut self, cut: &VerifiedTairaCut) -> Result<TairaStoreTail> {
        let store = &mut self.store;
        Kura::reject_retired_snapshot_tail(&store.path_to_blockchain)?;
        for stage in [
            store.da_block_rewrite_stage_path(),
            store.eviction_compaction_stage_path(),
        ] {
            match std::fs::symlink_metadata(&stage) {
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err(super::Error::IO(error, stage).into()),
                Ok(_) => {
                    return Err(TairaAppendError::Store(
                        "an unfinished storage rewrite must be completed by its own release",
                    ));
                }
            }
        }
        let archived = cut.boundary.last_archived;
        let marker = store
            .read_commit_marker()?
            .ok_or(TairaAppendError::Store("the commit marker is missing"))?;
        let tail = if marker.count == archived {
            TairaStoreTail::Archived
        } else if marker.count == cut.complete() {
            TairaStoreTail::Complete
        } else {
            return Err(TairaAppendError::Height {
                found: marker.count,
                archived,
            });
        };
        let count = usize::try_from(marker.count).map_err(super::Error::from)?;
        let published = store.read_block_hashes(0, count)?;
        for ((height, found), expected) in (1..).zip(&published).zip(&cut.hashes) {
            if found != expected {
                return Err(TairaAppendError::Block { height });
            }
        }
        if marker.tip_hash != published.last().copied() {
            return Err(TairaAppendError::Store(
                "the commit marker names another last block",
            ));
        }
        let end = store.data_end_for_index_prefix(archived)?;
        let last = store.read_block_index(archived.saturating_sub(1))?;
        if last.is_evicted() || last.start.checked_add(last.length) != Some(end) {
            return Err(TairaAppendError::Store(
                "the last archived block is not at the end of the block data",
            ));
        }
        self.compare_new_blocks(cut, end, tail)?;
        Ok(tail)
    }

    /// Compare all bytes after A with the two new blocks.
    ///
    /// In a complete store every byte must be there. After an interrupted append a file can be
    /// shorter and can hold zeros where the write did not arrive.
    fn compare_new_blocks(
        &mut self,
        cut: &VerifiedTairaCut,
        end: u64,
        tail: TairaStoreTail,
    ) -> Result<()> {
        let archived = cut.boundary.last_archived;
        let [first, second] = &cut.frames;
        let first_length = u64::try_from(first.len()).map_err(super::Error::from)?;
        let second_length = u64::try_from(second.len()).map_err(super::Error::from)?;
        let second_start = end
            .checked_add(first_length)
            .ok_or(TairaAppendError::Store("the block data is too long"))?;
        let slots = [
            BlockIndex {
                start: end,
                length: first_length,
            }
            .encode(),
            BlockIndex {
                start: second_start,
                length: second_length,
            }
            .encode(),
        ];
        let hashes: [&[u8; Hash::LENGTH]; 2] =
            [cut.facts.first.as_ref(), cut.facts.second.as_ref()];
        let store = &mut self.store;
        compare_suffix(store.ensure_data_file()?, end, [first, second], tail, cut)?;
        compare_suffix(
            store.ensure_hashes_file()?,
            archived.saturating_mul(super::SIZE_OF_BLOCK_HASH),
            [hashes[0], hashes[1]],
            tail,
            cut,
        )?;
        compare_suffix(
            store.ensure_index_file()?,
            archived.saturating_mul(BlockIndex::SIZE),
            [&slots[0], &slots[1]],
            tail,
            cut,
        )
    }

    /// Compare every archived frame of the store with its staged original decision, so that
    /// nothing is added to a store that a strict start would refuse.
    fn check_archive(&mut self, cut: &VerifiedTairaCut) -> Result<()> {
        let store = &mut self.store;
        let data_len = store.data_file_len()?;
        let mut buffer = Vec::new();
        for (height, expected) in (1..=cut.boundary.last_archived).zip(&cut.hashes) {
            let slot = store.read_block_index(height.saturating_sub(1))?;
            let wire = store
                .read_committed_slot(height, &slot, data_len, &mut buffer)?
                .ok_or(TairaAppendError::Block { height })?;
            let proof = read_proof(&cut.staged, height)?;
            if proof.block_header.hash() != *expected {
                return Err(history(height)("staged decision changed".into()));
            }
            same_archived_execution(&proof, wire)
                .map_err(|_| TairaAppendError::Block { height })?;
        }
        Ok(())
    }

    /// Whether the store holds A+1 and A+2. If it does, they are durable afterwards: a crash of
    /// step 1 can follow the rename of the commit marker and precede its directory sync.
    fn confirm_complete(&mut self, cut: &VerifiedTairaCut) -> Result<bool> {
        if self.tail(cut)? != TairaStoreTail::Complete {
            return Ok(false);
        }
        self.store.confirm_commit_marker(&cut.marker())?;
        Ok(true)
    }

    /// Remove the unpublished rest of an interrupted append. [`Self::tail`] has shown that every
    /// byte of it is a byte of the two new blocks or a zero, and that the marker names A.
    fn discard_unpublished(&mut self, archived: u64) -> Result<()> {
        let store = &mut self.store;
        super::remove_commit_marker_temp_and_sync(
            &store.commit_marker_path().with_extension("norito.tmp"),
        )?;
        let index_len = archived.saturating_mul(BlockIndex::SIZE);
        store
            .ensure_index_file()?
            .try_io(|file| file.set_len(index_len))?;
        store.truncate_hashes_to_count(archived)?;
        store.truncate_data_to_index(archived)?;
        Ok(())
    }
}

/// Compare a journal from `start` to its end with the frames, hashes or slots of A+1 and A+2.
fn compare_suffix(
    file: &mut FileWrap,
    start: u64,
    expected: [&[u8]; 2],
    tail: TairaStoreTail,
    cut: &VerifiedTairaCut,
) -> Result<()> {
    let interrupted = tail == TairaStoreTail::Archived;
    let mut left = file
        .try_io(|file| file.metadata().map(|metadata| metadata.len()))?
        .checked_sub(start)
        .ok_or(TairaAppendError::Store("a journal ends before A"))?;
    file.try_io(|file| file.seek(SeekFrom::Start(start)))?;
    let mut buffer = vec![0; COMPARE_BYTES];
    for (height, part) in (cut.boundary.last_archived.saturating_add(1)..).zip(expected) {
        for ours in part.chunks(COMPARE_BYTES) {
            let wanted = u64::try_from(ours.len()).map_err(super::Error::from)?;
            let present = wanted.min(left);
            if present < wanted && !interrupted {
                return Err(TairaAppendError::Block { height });
            }
            let length = usize::try_from(present).map_err(super::Error::from)?;
            let found = &mut buffer[..length];
            file.try_io(|file| file.read_exact(found))?;
            if found
                .iter()
                .zip(ours)
                .any(|(found, ours)| found != ours && !(interrupted && *found == 0))
            {
                return Err(TairaAppendError::Block { height });
            }
            left -= present;
        }
    }
    if left != 0 {
        return Err(TairaAppendError::Store(
            "a journal holds bytes after the two new blocks",
        ));
    }
    Ok(())
}

/// Report where a stopped store ends. This changes nothing on disk.
///
/// # Errors
/// Refuses a running node, a store that ends elsewhere, and any byte that differs from the
/// verified history or from the two new blocks.
pub fn read_store_tail(store_root: &Path, cut: &VerifiedTairaCut) -> Result<TairaStoreTail> {
    StoppedStore::open_read_only(store_root)?.tail(cut)
}

/// Step 1: add the certified A+1 and A+2 to a stopped store that ends at A.
///
/// Both blocks are written after the last published block and become visible together, when the
/// commit marker is renamed. After a crash the store ends at A or at A+2, and a repeated call
/// completes it with the same bytes.
///
/// # Errors
/// Refuses a running node, a store that ends elsewhere, an archived frame that differs from its
/// original decision, another A+1 or A+2, and unknown bytes after the last block. No published
/// block is changed in any case.
pub fn append_cut_blocks(store_root: &Path, cut: &VerifiedTairaCut) -> Result<TairaCutStep> {
    let mut seat = StoppedStore::open(store_root)?;
    let archived = cut.boundary.last_archived;
    let tail = seat.tail(cut)?;
    seat.check_archive(cut)?;
    if tail == TairaStoreTail::Complete {
        // A crash can follow the rename and precede its directory sync.
        seat.store.confirm_commit_marker(&cut.marker())?;
        return Ok(TairaCutStep::AlreadyPresent);
    }
    seat.discard_unpublished(archived)?;
    let [first, second] = &cut.blocks;
    seat.store
        .append_block_batch_at(archived, &[first, second], 0, None)?;
    if seat.tail(cut)? != TairaStoreTail::Complete {
        return Err(TairaAppendError::Store("the append was not published"));
    }
    Ok(TairaCutStep::Written)
}

/// Step 2: write the encoding pins of the cut into the seat's `pq-finality` directory.
///
/// From then on a start of the new release accepts this store only with A+1, A+2 and an unchanged
/// archive, and `TairaArchiveV1::open_at_cut` refuses this directory. So the run cannot make
/// anything again, and the store must be complete first. It is compared once more, and both
/// blocks are made durable, before the file is written. `maximum` is the seat's
/// `kura.native_context_archive_max_bytes`.
///
/// Only step 1b may write A+1's record, because it makes the file durable. This step compares
/// the record and syncs its folder, but not the file. If somebody copies the record into
/// `native-contexts` by hand, a power loss after this step can leave a damaged file. Then a start
/// is refused, and step 1b refuses too, because it never replaces a record. The operator removes
/// the damaged file and repeats the steps from step 1.
///
/// # Errors
/// Refuses while the store does not durably hold the verified A+1 and A+2, refuses an absent
/// record of A+1 and any other than the signed one, refuses an archived frame that differs from
/// its original decision, and refuses a boundary file with any other content. An existing file is
/// never replaced.
pub fn write_cut_boundary(
    store_root: &Path,
    cut: &VerifiedTairaCut,
    maximum: NonZeroUsize,
    budget: &AllocationBudget,
) -> Result<TairaCutStep> {
    let refuse = TairaAppendError::Boundary;
    // The lock is held until the file is durable.
    let mut seat = StoppedStore::open(store_root)?;
    if !seat.confirm_complete(cut)? {
        return Err(refuse("the store does not hold A+1 and A+2 yet".into()));
    }
    cut.confirm_context(store_root, maximum, budget)?;
    seat.check_archive(cut)?;
    let bytes = norito::encode_canonical(&cut.boundary).map_err(|e| refuse(e.to_string()))?;
    let step = match cut
        .root
        .read_optional(ENCODING_PINS, ENCODING_PINS_MAX_BYTES)
        .map_err(|e| refuse(e.to_string()))?
    {
        Some(found) if found.as_slice() == bytes => TairaCutStep::AlreadyPresent,
        Some(_) => return Err(refuse("the existing file names another cut".into())),
        None => {
            cut.root
                .write_atomic(ENCODING_PINS, &bytes, PublishMode::CreateNew)
                .map_err(|e| refuse(e.to_string()))?;
            TairaCutStep::Written
        }
    };
    cut.root.sync().map_err(|e| refuse(e.to_string()))?;
    if TairaArchiveV1::read_boundary(&cut.root).map_err(refuse)? != cut.boundary {
        return Err(refuse("the written file reads back differently".into()));
    }
    Ok(step)
}

#[cfg(test)]
pub(crate) mod tests;
