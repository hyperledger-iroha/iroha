//! Checkpoints of the original Taira network, which start above its last archived block.
//!
//! The ordinary trust rule stays: the caller selects the checkpoint independently of every
//! response. On this network that is not enough. A walk that restarts returns to the last
//! archived block, and only the checkpoint names it. So the caller must also supply the
//! encoding boundary that it expects, pinned in its own release like the network. Without it no
//! checkpoint of this network loads. This is the working choice under owner question 26.
//!
//! The import compares that boundary first. It then authenticates the original genesis bytes,
//! the quorum of the last archived decision and the tip. It compares every archived decision
//! that the window repeats.

use super::*;
use crate::sumeragi_finality::taira_history::{
    TairaEncodingBoundaryV1,
    checkpoint_root::TairaCheckpointRootV1,
    migration::{MigrationError, TairaMigrationEvidenceV1},
};

impl SumeragiFinalityCheckpoint {
    /// Whether this claims the original Taira network. No other network can have its identity,
    /// because a network identity is the hash of the genesis block.
    pub(super) fn is_original_taira(&self) -> bool {
        self.network_id.as_bytes() == &pq::TAIRA_NETWORK_ID_V1
    }

    /// First height that the decision window can hold.
    ///
    /// # Errors
    /// The original Taira network without one canonical root frame.
    pub(super) fn window_base(&self) -> Result<u64, FinalityReadError> {
        if !self.is_original_taira() {
            return Ok(1);
        }
        Ok(TairaCheckpointRootV1::decode(&self.genesis_wire)?.last_archived())
    }
}

/// Refuse a checkpoint of the original Taira network whose caller supplied no boundary.
///
/// # Errors
/// Every checkpoint of that network. Every other network passes.
pub(super) fn refuse_without_boundary(
    selected: &SumeragiFinalityCheckpoint,
) -> Result<(), FinalityError> {
    need(
        !selected.is_original_taira(),
        "a checkpoint of the original Taira network requires the caller's encoding boundary",
    )
}

impl SumeragiFinalityVerifier {
    /// Import a selected checkpoint together with the encoding boundary that the caller expects.
    ///
    /// Use this in a client that can serve the original Taira network and others. `boundary` is
    /// the value that the client's own release pins for its network, and `None` for every
    /// network without one. Never take it from the checkpoint, from a server or from the party
    /// that exported the checkpoint. A client that loads a checkpoint which it saved itself
    /// passes [`Self::taira_encoding_boundary`] of the verifier that it already selected.
    ///
    /// Without a boundary this is exactly [`Self::from_trusted_checkpoint_with_tip`].
    ///
    /// # Errors
    /// A checkpoint of the original Taira network without a boundary, any field that differs
    /// from it, a boundary for another network, and every ordinary import failure.
    pub fn from_trusted_checkpoint_at_boundary(
        checkpoint: &SumeragiFinalityCheckpoint,
        network: &NetworkId,
        chain_id: &str,
        boundary: Option<&TairaEncodingBoundaryV1>,
    ) -> Result<(Self, VerifiedSumeragiBlock), FinalityReadError> {
        let Some(expected) = boundary else {
            return Self::from_trusted_checkpoint_with_tip(checkpoint, network, chain_id);
        };
        need(
            checkpoint.is_original_taira(),
            "only a checkpoint of the original Taira network has an encoding boundary",
        )?;
        import(checkpoint, network, chain_id, expected)
    }

    /// Refuse a target that no client can read, before any proof of it is requested.
    ///
    /// On the original Taira network a transaction at or below the last archived block cannot
    /// be confirmed by a client of the current format. Such a height, also a false one from a
    /// server, is no proof failure and says nothing about the transaction. Every other network
    /// has no such height.
    ///
    /// # Errors
    /// `height` is at or below the last archived block of this network.
    pub fn check_readable_height(&self, height: u64) -> Result<(), FinalityReadError> {
        need(
            self.taira_encoding_boundary()
                .is_none_or(|boundary| height > boundary.last_archived),
            "the requested block is before the archive boundary of the original Taira network",
        )?;
        Ok(())
    }
}

/// What one checkpoint file of the original Taira network contains, for its publisher.
///
/// Every value is computed from the file itself, on the machine that reads it. Nothing here
/// rests on what the exporting host reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TairaCheckpointSummaryV1 {
    /// The boundary that the file names. It equals the one that the publisher expects.
    pub boundary: TairaEncodingBoundaryV1,
    /// Height of the checkpoint.
    pub height: u64,
    /// Block at that height.
    pub block_hash: HashOf<BlockHeader>,
    /// Execution result certified for that block.
    pub result: [u8; 32],
    /// Identity of the consensus header and the result together.
    pub context_id: Hash,
    /// Epoch that signed the block.
    pub epoch: u64,
    /// Last height of that epoch.
    pub epoch_last_height: u64,
    /// The committee of that epoch, in its certified order.
    pub committee: Vec<PublicKey>,
    /// Whether the expected boundary fixes this committee.
    ///
    /// It does while the epoch of the first current block lasts. The block then has a quorum of
    /// keys that no exporter can choose. After it the file alone proves less: compare height,
    /// block, result and context with independent validators as well.
    pub committee_fixed_by_boundary: bool,
    /// Block A+2 and its execution result, if the file holds that decision.
    ///
    /// At a tip of A+2 this is the tip. At A+3 the tip names it as its parent, under the
    /// signatures of its own quorum. At every higher tip it is only a claim of the file.
    pub second_current: Option<(HashOf<BlockHeader>, [u8; 32])>,
}

impl TairaCheckpointSummaryV1 {
    /// Whether the signed handoff proves the tip of this file.
    ///
    /// `evidence` is the one that all four validators signed together with [`Self::boundary`].
    /// It names the one block A+2 that they hold. What the file proves depends on its height:
    ///
    /// | Tip | What ties the tip to the handoff | Answer |
    /// |---|---|---|
    /// | A+1 | The boundary names this block and this result. The file holds no A+2. | `true` |
    /// | A+2 | The evidence names this block and this result. | `true` |
    /// | A+3 | A quorum of the committee that the boundary fixes signed the tip, and the tip names the signed A+2 and its result as its parent. | `true` |
    /// | above | Nothing. At A+4 the file repeats A+2, but no signed header in it names A+2. Higher up it holds no A+2 at all. The same quorum can have signed this tip over another A+2. | `false` |
    ///
    /// # Errors
    /// The file holds another block A+2 than the signed one, or the same block with another
    /// result. At every height this refuses the file: no honest store can export it.
    pub fn tip_proven_by(
        &self,
        evidence: &TairaMigrationEvidenceV1,
    ) -> Result<bool, MigrationError> {
        if let Some((block, result)) = self.second_current {
            evidence.check_successor(block, result)?;
        }
        Ok(match self.height.checked_sub(self.boundary.last_archived) {
            Some(1) => true,
            Some(2) => self.second_current.is_some(),
            Some(3) => self.second_current.is_some() && self.committee_fixed_by_boundary,
            _ => false,
        })
    }

    /// Load `bytes` exactly as a client does and describe what they contain.
    ///
    /// Take `expected` from the handoff that the four validators signed, never from the file or
    /// from its exporter.
    ///
    /// # Errors
    /// Every refusal of [`SumeragiFinalityVerifier::from_trusted_checkpoint_at_boundary`], and
    /// malformed or noncanonical bytes.
    pub fn read(
        bytes: &[u8],
        expected: &TairaEncodingBoundaryV1,
    ) -> Result<Self, FinalityReadError> {
        let checkpoint = SumeragiFinalityCheckpoint::decode_canonical(bytes)?;
        let (verifier, tip) = SumeragiFinalityVerifier::from_trusted_checkpoint_at_boundary(
            &checkpoint,
            &expected.network,
            pq::TAIRA_CHAIN_ID_V1,
            Some(expected),
        )?;
        let root = verifier
            .taira_current_root()
            .ok_or_else(|| FinalityError("Taira checkpoint has no archived root".into()))?;
        let epoch = &tip.commitment().schedule.current;
        let second_current = checkpoint
            .decisions
            .iter()
            .find(|saved| saved.height.checked_sub(expected.last_archived) == Some(2))
            .map(|saved| (saved.block_hash, saved.result));
        Ok(Self {
            boundary: *root.boundary(),
            height: tip.height(),
            block_hash: tip.header().hash(),
            result: tip.result().0,
            context_id: tip.context_id(),
            epoch: epoch.authorization.epoch,
            epoch_last_height: epoch.authorization.last_height,
            committee: epoch
                .committee
                .iter()
                .map(|member| member.validator.public_key().clone())
                .collect(),
            committee_fixed_by_boundary: root.first_current_epoch() == epoch,
            second_current,
        })
    }
}

/// Authenticate one independently selected checkpoint above the archive.
///
/// # Errors
/// Another boundary, network, chain or genesis, a tip at or below the last archived block, a
/// changed archived decision, a missing decision of an open election, a changed first current
/// block or epoch, or any failure of the ordinary tip check.
fn import(
    selected: &SumeragiFinalityCheckpoint,
    network: &NetworkId,
    chain_id: &str,
    expected: &TairaEncodingBoundaryV1,
) -> Result<(SumeragiFinalityVerifier, VerifiedSumeragiBlock), FinalityReadError> {
    // The same workspace rule as the ordinary import: an enclosing decoder owner disables reuse.
    let mut validation = (!norito::core::decode_limits_active()).then(EpochValidationScope::new);
    let root = TairaCheckpointRootV1::decode(&selected.genesis_wire)?;
    // Before any other claim of the file is used.
    root.expect_boundary(expected)?;
    let base = root.last_archived();
    selected.validate_bounds_from(base, validation.as_mut())?;
    need(
        selected.network_id == *network && selected.chain_id == chain_id,
        "checkpoint differs from independently selected network or chain",
    )?;
    let mut verifier = root.into_verifier(expected, selected.genesis_wire.clone())?;
    need(
        verifier.chain_id == selected.chain_id
            && verifier.genesis_committee == selected.genesis_committee,
        "checkpoint differs from the original Taira chain or genesis committee",
    )?;
    let start = verifier
        .taira_current_root()
        .ok_or_else(|| FinalityError("Taira checkpoint has no archived root".into()))?;
    for saved in &selected.decisions {
        if saved.height <= base {
            need(
                start
                    .archived_decision(saved.height)
                    .is_some_and(|decision| {
                        CheckpointDecision::capture(saved.height, decision) == *saved
                    }),
                "checkpoint changes an archived Taira decision",
            )?;
        }
        start.check_first_current(saved.height, saved.block_hash, saved.result)?;
        start.check_first_current_epoch(saved.height, &saved.schedule.current)?;
    }
    let (earlier, window) = selected
        .decisions
        .split_at(selected.decisions.len() - window_len(selected.height(), base));
    // The archive cannot be read again, so a client could never fetch this decision later. It
    // would stop for good at the block that settles the election.
    need(
        !earlier.is_empty()
            || window.get(1).is_none_or(|next| {
                start
                    .election_during(&next.schedule.current)
                    .is_none_or(|slot| window.iter().any(|saved| saved.height == slot.height()))
            }),
        "checkpoint omits the archived decision of an open Taira election",
    )?;
    let prior_selection = earlier
        .first()
        .map(|decision| Box::new(decision.decision()));
    let decisions = window
        .iter()
        .map(|decision| (decision.height, decision.decision()))
        .collect();
    verifier.prior_selection = prior_selection;
    verifier.decisions = decisions;
    let tip =
        verifier.verify_retained_decision_with_validation(&selected.tip, validation.as_mut())?;
    Ok((verifier, tip))
}

/// Test-only change of one saved decision, gated like `sumeragi_finality::test_fixtures`.
///
/// The saved decisions are private, so a negative test in another crate cannot reach them.
#[cfg(any(test, all(feature = "test-fixtures", feature = "transparent_api")))]
impl SumeragiFinalityCheckpoint {
    /// Flip one bit in the saved copy of the decision at `height`. For tests only.
    ///
    /// `field` selects the core hash (0), the result (1) or the committee digest (any other).
    ///
    /// # Panics
    /// This checkpoint has no saved decision at `height`.
    #[must_use]
    pub fn with_changed_decision_for_tests(mut self, height: u64, field: u8) -> Self {
        let saved = self
            .decisions
            .iter_mut()
            .find(|decision| decision.height == height)
            .expect("saved decision at this height");
        let bytes = match field {
            0 => &mut saved.core_hash,
            1 => &mut saved.result,
            _ => &mut saved.committee_digest,
        };
        bytes[0] ^= 1;
        self
    }
}

#[cfg(all(test, feature = "transparent_api"))]
mod tests;
