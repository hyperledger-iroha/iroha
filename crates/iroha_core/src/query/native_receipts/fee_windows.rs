//! Consecutive bounded fee evidence windows from one immutable State view.
//!
//! A period that exceeds one window's block or byte limit is split into windows that share
//! their boundary blocks. The windows are produced, verified and handed over one at a time.
//! Finality proofs are read in short batches that resume from the previous batch, so the cost
//! follows the length of the period and not the height of the chain.

use super::{MAX_FEE_EVIDENCE_WINDOW_BYTES, fee_evidence_from_source, original_source_from_proof};
use crate::{
    state::StateReadOnly,
    sumeragi::{
        certified_chain::FinalityPrefixCheckpoints,
        finality::{
            NativeFinalityProofBudget, NativeFinalityProofInterval,
            NativeFinalityProofIntervalLimits, NativeFinalityProofSource, build_proof_interval,
            native_finality_frame_budget_bytes,
        },
    },
};
use iroha_allocation::{AllocationBudget, AllocationReservation};
use iroha_data_model::{
    fee_evidence::{
        FeeEvidenceChainVerifierV1, FeeEvidenceFinalizedBlockV1, FeeEvidenceTrustAnchorV1,
        FeeEvidenceWindowProofV1,
    },
    sumeragi::finality::NATIVE_FINALITY_MAX_BLOCK_COUNT,
    sumeragi_finality::{CertifiedResultScope, MAX_FINALITY_BLOCK_BYTES, SumeragiFinalityProof},
};
use std::{
    num::{NonZeroU64, NonZeroUsize},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

/// Largest number of consecutive finality proofs read at once.
const FINALITY_BATCH_PROOFS: u64 = 64;
/// Frame bytes of the proofs retained by one batch.
const FINALITY_BATCH_BYTES: usize = 64 * 1024 * 1024;
/// Working set of the native verifier while it reads one batch.
const FINALITY_GRAPH_BYTES: usize = 256 * 1024 * 1024;
/// Limit for one batch. The first one authenticates the whole prefix below the opening.
const FINALITY_BATCH_DEADLINE: Duration = Duration::from_hours(24);

/// Produce the complete period between the anchor's checkpoints as consecutive windows.
///
/// `publish` receives each window in ascending order. Every window has at least two blocks,
/// at most [`NATIVE_FINALITY_MAX_BLOCK_COUNT`] blocks and a canonical frame of at most
/// `maximum` bytes, itself limited to [`MAX_FEE_EVIDENCE_WINDOW_BYTES`]. Each window after the
/// first repeats the last block of the previous one. Every window is verified as the next part
/// of the chain before it is handed over, and is not retained afterwards. The windows form
/// evidence for the period only after this function succeeds.
///
/// The caller must independently authenticate the anchor's opening checkpoint and closing
/// block.
///
/// # Errors
/// Invalid bounds, an anchor of another chain, missing or corrupt historical evidence, two
/// consecutive blocks that cannot fit into one window, or a refusal by `publish`.
pub fn fee_evidence_windows(
    view: &impl StateReadOnly,
    anchor: &FeeEvidenceTrustAnchorV1,
    maximum: usize,
    mut publish: impl FnMut(FeeEvidenceWindowProofV1) -> Result<(), String>,
) -> Result<(), String> {
    let opening = anchor.opening_height();
    if maximum == 0 || opening < 2 || anchor.closing_height <= opening {
        return Err("invalid native fee evidence period or window byte limit".into());
    }
    // Refuse a foreign or unavailable selection before walking its authenticated prefix.
    // The independent chain verifier below still binds both decisions.
    let local_hash = |height: u64| {
        usize::try_from(height - 1)
            .ok()
            .and_then(|index| view.block_hashes().get(index))
            .copied()
    };
    if anchor.network_id != *view.network_id()
        || anchor.opening_checkpoint.network_id() != anchor.network_id
        || anchor.opening_checkpoint.chain_id() != view.chain_id().as_str()
        || local_hash(opening) != Some(anchor.opening_block_hash())
        || local_hash(anchor.closing_height) != Some(anchor.closing_block_hash)
    {
        return Err("native fee anchor differs from the selected chain or committed bounds".into());
    }
    let scope = view
        .native_execution_tip()
        .ok_or("native execution scope is unavailable")?
        .root_scope()
        .into();
    let mut verifier = Some(FeeEvidenceChainVerifierV1::new(anchor)?);
    let mut seal = |window: FeeEvidenceWindowProofV1| {
        let chain = verifier
            .as_mut()
            .ok_or("fee evidence continues after its pinned closing")?;
        chain.verify_window(&window, |_, _| Ok(()))?;
        if chain.reached_closing()
            && let Some(complete) = verifier.take()
        {
            complete.finish()?;
        }
        publish(window)
    };
    let mut proofs = CertifiedProofs::new(view, anchor.closing_height)?;
    let mut windows = WindowSplitter::new(maximum.min(MAX_FEE_EVIDENCE_WINDOW_BYTES));
    for height in opening..=anchor.closing_height {
        let block = finalized_block(view, scope, height, proofs.read(height)?)?;
        windows.push(block, &mut seal)?;
    }
    windows.finish(&mut seal)?;
    if verifier.is_some() {
        return Err("fee evidence ends before its pinned closing".into());
    }
    Ok(())
}

/// Join one certified block to its complete accounting corpus from the original archive.
fn finalized_block(
    view: &impl StateReadOnly,
    scope: CertifiedResultScope,
    height: u64,
    finality: SumeragiFinalityProof,
) -> Result<FeeEvidenceFinalizedBlockV1, String> {
    let source = original_source_from_proof(view, height, scope, finality)?;
    let evidence = fee_evidence_from_source(&source, height)?;
    let (policy_witness, _) =
        crate::receiver_snapshot::validation_fee_policy_witness_proof_v1(source.witness.get())?;
    let registry = evidence.registry().cloned();
    Ok(FeeEvidenceFinalizedBlockV1 {
        finality: source.finality,
        evidence,
        policy_witness,
        registry,
    })
}

/// Split ascending blocks into windows that share their boundary block.
struct WindowSplitter {
    maximum: usize,
    window: FeeEvidenceWindowProofV1,
    /// Encoded payload length of every block in the open window, and their sum.
    sizes: Vec<usize>,
    payload: usize,
}
impl WindowSplitter {
    fn new(maximum: usize) -> Self {
        Self {
            maximum,
            window: FeeEvidenceWindowProofV1 {
                version: 1,
                blocks: Vec::new(),
            },
            sizes: Vec::new(),
            payload: 0,
        }
    }

    /// Append the next block, first closing the open window if the block cannot join it.
    fn push(
        &mut self,
        block: FeeEvidenceFinalizedBlockV1,
        seal: &mut impl FnMut(FeeEvidenceWindowProofV1) -> Result<(), String>,
    ) -> Result<(), String> {
        let size = {
            let _flags =
                norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
            norito::core::encoded_payload_len_bounded(&block, self.maximum).map_err(|error| {
                format!(
                    "fee window byte limit at height {}: {error}",
                    block.finality.height()
                )
            })?
        };
        while self.window.blocks.len() >= NATIVE_FINALITY_MAX_BLOCK_COUNT
            || self.payload.saturating_add(size) > self.maximum
        {
            self.close(seal)?;
        }
        self.window
            .blocks
            .try_reserve(1)
            .and_then(|()| self.sizes.try_reserve(1))
            .map_err(|error| error.to_string())?;
        self.window.blocks.push(block);
        self.sizes.push(size);
        self.payload += size;
        Ok(())
    }

    /// Close every window that still has a block after its opening.
    fn finish(
        &mut self,
        seal: &mut impl FnMut(FeeEvidenceWindowProofV1) -> Result<(), String>,
    ) -> Result<(), String> {
        while self.window.blocks.len() > 1 {
            self.close(seal)?;
        }
        Ok(())
    }

    /// Hand over the longest prefix whose exact frame fits, and reopen on its last block.
    ///
    /// The payload lengths do not include sequence and frame overhead. Blocks that only the
    /// exact count excludes move to the next window. Every call advances the opening block.
    fn close(
        &mut self,
        seal: &mut impl FnMut(FeeEvidenceWindowProofV1) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut later = Vec::new();
        loop {
            let fits = {
                let _flags =
                    norito::core::DecodeFlagsGuard::enter(norito::core::default_encode_flags());
                norito::core::encoded_frame_len_bounded(&self.window, self.maximum).is_ok()
            };
            match self.window.blocks.len() {
                2.. if fits => break,
                3.. => later.extend(self.window.blocks.pop()),
                _ => {
                    return Err(format!(
                        "two consecutive fee evidence blocks exceed the window byte limit of {} bytes",
                        self.maximum
                    ));
                }
            }
        }
        let boundary = self
            .window
            .blocks
            .last()
            .cloned()
            .ok_or("fee evidence window has no closing block")?;
        let mut next = vec![boundary];
        next.extend(later.into_iter().rev());
        let closed = std::mem::replace(&mut self.window.blocks, next);
        // The boundary block stays in the open window.
        self.payload -= self.sizes.drain(..closed.len() - 1).sum::<usize>();
        seal(FeeEvidenceWindowProofV1 {
            version: 1,
            blocks: closed,
        })
    }
}

/// Natively verified finality proofs in ascending order, retained one batch at a time.
///
/// Each batch resumes from the prefix that the previous one completed and rechecks that
/// prefix's stored frame. A changed source refuses or restarts at signed genesis.
struct CertifiedProofs<'v, V: StateReadOnly> {
    view: &'v V,
    closing: u64,
    batch: u64,
    held: Option<NativeFinalityProofInterval>,
    checkpoints: FinalityPrefixCheckpoints,
    cache: AllocationBudget,
    owner: NativeFinalityProofBudget,
    /// Working set of `owner`, admitted from the State pool for this reader's lifetime.
    _reservation: AllocationReservation,
}
impl<'v, V: StateReadOnly> CertifiedProofs<'v, V> {
    fn new(view: &'v V, closing: u64) -> Result<Self, String> {
        let frames = usize::try_from(FINALITY_BATCH_PROOFS)
            .ok()
            .and_then(|proofs| {
                native_finality_frame_budget_bytes(
                    FINALITY_BATCH_BYTES,
                    MAX_FINALITY_BLOCK_BYTES,
                    proofs,
                )
            })
            .ok_or("invalid finality batch bounds")?;
        let cache = view.execution_budget();
        let reservation = cache
            .try_reserve_bytes(frames.saturating_add(FINALITY_GRAPH_BYTES))
            .map_err(|error| error.to_string())?;
        Ok(Self {
            view,
            closing,
            batch: FINALITY_BATCH_PROOFS,
            held: None,
            checkpoints: FinalityPrefixCheckpoints::new(),
            cache,
            owner: NativeFinalityProofBudget::new(
                AllocationBudget::new(frames),
                AllocationBudget::new(FINALITY_GRAPH_BYTES),
                norito::canonical_decode_limits(MAX_FINALITY_BLOCK_BYTES),
            ),
            _reservation: reservation,
        })
    }

    fn read(&mut self, height: u64) -> Result<SumeragiFinalityProof, String> {
        let retained = self.held.as_ref().and_then(|held| {
            let index = usize::try_from(height.checked_sub(held.from_height())?).ok()?;
            held.proof(index).cloned()
        });
        if let Some(proof) = retained {
            return Ok(proof);
        }
        // The previous batch retires before the next one uses the same working set.
        self.held = None;
        loop {
            let last = height.saturating_add(self.batch - 1).min(self.closing);
            match self.read_batch(height, last) {
                Ok(batch) => {
                    let proof = batch
                        .proof(0)
                        .cloned()
                        .ok_or("finality batch has no proofs")?;
                    self.held = Some(batch);
                    self.batch = self.batch.saturating_mul(2).min(FINALITY_BATCH_PROOFS);
                    return Ok(proof);
                }
                // Large blocks can exceed the working set of a whole batch. Fewer blocks
                // undergo the same checks, and one block reports the exact refusal.
                Err(_) if last > height => self.batch = (last - height).div_ceil(2),
                Err(error) => return Err(error),
            }
        }
    }

    fn read_batch(&self, from: u64, to: u64) -> Result<NativeFinalityProofInterval, String> {
        let source = NativeFinalityProofSource::new(
            self.view.chain_id(),
            self.view.network_id(),
            self.view.block_hashes(),
            self.view.kura(),
        )
        .with_checkpoints(&self.checkpoints, &self.cache);
        let limits = NativeFinalityProofIntervalLimits::new(
            NonZeroU64::new(from).ok_or("finality batch opens at height zero")?,
            NonZeroU64::new(to).ok_or("finality batch closes at height zero")?,
            NonZeroUsize::new(MAX_FINALITY_BLOCK_BYTES).ok_or("zero finality block bound")?,
            NonZeroUsize::new(FINALITY_BATCH_BYTES).ok_or("zero finality batch bound")?,
            Instant::now()
                .checked_add(FINALITY_BATCH_DEADLINE)
                .ok_or("finality batch deadline overflow")?,
        )
        .map_err(|error| error.to_string())?;
        build_proof_interval(&source, &self.owner, &limits, &AtomicBool::new(false))
            .map_err(|error| format!("native finality at height {from}: {error}"))
    }
}

#[cfg(test)]
mod tests;
