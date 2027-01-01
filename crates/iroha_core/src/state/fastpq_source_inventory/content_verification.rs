//! Exact final recorder and ordinary-witness contents checked against the private source seal.
//!
//! These checks borrow the complete original public fields. They do not repair digests, sort
//! supplied bundles, construct a tree or trace, or inspect private paths. Exact owned counts
//! bound occurrence traversal before public hashing; the local seal does not define a new
//! untrusted-network byte budget. The caller owns atomic recorder draining and failure latching.

use std::collections::BTreeMap;

use iroha_crypto::Hash;
use iroha_data_model::{
    block::consensus::ExecWitness,
    fastpq::{TransferTranscript, TransferTranscriptBundle},
};

use super::{
    FastpqSourceInventoryV1, RecorderTranscripts,
    public_seal::{SourceTranscriptSeal, seal_public_transcript_bundles, seal_public_transcripts},
};

#[cfg(test)]
thread_local! {
    static MAP_SEAL_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One checked drain. Synthetic writes can only edit the ordinary part.
/// The original bundles move directly from the recorder to the final witness.
pub(in crate::state) struct DrainedWitness<'a> {
    inventory: Option<&'a FastpqSourceInventoryV1>,
    /// Only an untouched recorder copy preserves private paths as well as the
    /// checked public seal. Independent equivalent maps never receive this proof.
    original_limit: Option<u64>,
    bundles: Vec<TransferTranscriptBundle>,
    pub(in crate::state) ordinary: ExecWitness,
    // Retain the original charged keys and values through synthetic write assembly.
    amx: crate::exec_witness::AmxWrites,
}

impl<'a> DrainedWitness<'a> {
    pub(in crate::state) fn drain(inventory: &'a FastpqSourceInventoryV1) -> Result<Self, String> {
        // The recorder holds its lock through validation and moves each
        // (key, Vec) in BTreeMap order, preserving even the private paths.
        let mut original_limit = None;
        let (mut ordinary, amx) =
            crate::exec_witness::drain_exec_witness_for_capture(|recorded| {
                // Keep the complete ordered preflight under the recorder lock. Only
                // the original, unchanged copy already has the exact public hash.
                if let Some((original, limit)) = &recorded.original
                    && std::ptr::eq(original.as_ref(), inventory)
                    && RecorderTranscripts::unmetered_limit() == Some(*limit)
                {
                    inventory.preflight_final_transcript_map(recorded)?;
                    if RecorderTranscripts::unmetered_limit() == Some(*limit) {
                        original_limit = Some(*limit);
                        return Ok(());
                    }
                }
                inventory.verify_finalized_transcript_map(recorded)
            })?;
        Ok(Self {
            inventory: Some(inventory),
            amx,
            original_limit,
            bundles: std::mem::take(&mut ordinary.fastpq_transcripts),
            ordinary,
        })
    }

    /// Claim at most one staged sequence for the exact original recorder. A
    /// replacement can have identical public facts but different private paths.
    pub(in crate::state) fn finish_with_frames(
        self,
        block: &super::StateBlock<'_>,
        inventory: &FastpqSourceInventoryV1,
    ) -> Result<
        (
            ExecWitness,
            crate::exec_witness::AmxWrites,
            Option<super::staged_transcripts::WitnessFrames>,
        ),
        String,
    > {
        let frames = block.fastpq_source_quota_seal.as_ref().and_then(|seal| {
            if !std::ptr::eq(seal.inventory.as_ref(), inventory)
                || !std::ptr::eq(self.inventory?, inventory)
            {
                return None;
            }
            // The original drain consumes its opportunity even if a later
            // synthetic write is invalid. Foreign owners cannot take the slot.
            seal.transcript_frames.lock().ok()?.take()
        });
        let limit = self.original_limit;
        let (wire, amx) = self.finish(inventory)?;
        let frames = frames.filter(|frames| {
            limit.is_some_and(|limit| frames.current(limit, wire.fastpq_transcripts.len()))
        });
        Ok((wire, amx, frames))
    }

    /// Only the original inventory may reuse the exact ordered map preflight
    /// and public seal. Preserve every codec charge and nested depth check.
    pub(in crate::state) fn finish(
        mut self,
        inventory: &FastpqSourceInventoryV1,
    ) -> Result<(ExecWitness, crate::exec_witness::AmxWrites), String> {
        if !self.ordinary.fastpq_transcripts.is_empty() {
            return Err("synthetic witness writes supplied FASTPQ transcript bundles".into());
        }
        if !self
            .inventory
            .is_some_and(|original| std::ptr::eq(original, inventory))
            || !norito::core::unmetered_encode_root()
        {
            inventory.verify_ordinary_witness_bundles(&self.bundles)?;
        }
        self.ordinary.fastpq_transcripts = self.bundles;
        Ok((self.ordinary, self.amx))
    }
}

/// Independently supplied witnesses exercise the full ordinary bundle verifier.
#[cfg(test)]
impl From<ExecWitness> for DrainedWitness<'_> {
    fn from(mut ordinary: ExecWitness) -> Self {
        Self {
            inventory: None,
            amx: Default::default(),
            original_limit: None,
            bundles: std::mem::take(&mut ordinary.fastpq_transcripts),
            ordinary,
        }
    }
}

impl FastpqSourceInventoryV1 {
    /// Verify the exact finalized recorder map before any digest repair or witness publication.
    ///
    /// The caller must first require intact execution-owned source context and keep recorder
    /// validation and draining within the same lock. This method does not mutate the map or
    /// authenticate a supplied archive; it compares it with this privately retained execution seal.
    ///
    /// # Errors
    /// Rejects incomplete keys or counts, malformed ordinary identities, and any substituted
    /// public fact, including a missing finalized digest or changed atomic grouping.
    pub(crate) fn verify_finalized_transcript_map(
        &self,
        transcripts: &BTreeMap<Hash, Vec<TransferTranscript>>,
    ) -> Result<(), String> {
        self.preflight_final_transcript_map(transcripts)?;
        #[cfg(test)]
        MAP_SEAL_PASSES.set(MAP_SEAL_PASSES.get() + 1);
        self.verify_final_public_seal(seal_public_transcripts(transcripts)?)
    }

    fn preflight_final_transcript_map(
        &self,
        transcripts: &BTreeMap<Hash, Vec<TransferTranscript>>,
    ) -> Result<(), String> {
        self.preflight_final_transcript_entries(
            transcripts
                .iter()
                .map(|(key, bundle)| (key, bundle.as_slice())),
        )
    }

    /// Verify retained ordinary witness bundles without sorting or copying their contents.
    ///
    /// Ordinary bundle keys must already be strictly ordered, unique and equal to the owned
    /// execution-source key set. Each inner transcript must retain that same identity. Autonomous
    /// merge-lane evidence uses a different outer-identity rule and is not accepted by this API.
    ///
    /// # Errors
    /// Rejects any outer/inner identity, shape, count, ordering or public-content disagreement.
    pub(crate) fn verify_ordinary_witness_bundles(
        &self,
        bundles: &[TransferTranscriptBundle],
    ) -> Result<(), String> {
        self.preflight_final_transcript_entries(
            bundles
                .iter()
                .map(|bundle| (&bundle.entry_hash, bundle.transcripts.as_slice())),
        )?;
        self.verify_final_public_seal(seal_public_transcript_bundles(bundles)?)
    }

    fn preflight_final_transcript_entries<'a>(
        &self,
        entries: impl ExactSizeIterator<Item = (&'a Hash, &'a [TransferTranscript])>,
    ) -> Result<(), String> {
        if entries.len() != self.transcript_entry_hashes.len() {
            return Err(
                "FASTPQ final witness transcript keys differ from the owned inventory".into(),
            );
        }
        let mut transcript_count = 0;
        let mut delta_count = 0;
        for ((key, bundle), expected_key) in entries.zip(&self.transcript_entry_hashes) {
            // Comparison with the exact sorted set rejects both order changes and duplicate keys.
            if key != expected_key {
                return Err(
                    "FASTPQ final witness transcript keys differ from the owned inventory".into(),
                );
            }
            if bundle.is_empty() {
                return Err("FASTPQ final witness contains an empty transcript bundle".into());
            }
            transcript_count = checked_owned_count(
                transcript_count,
                bundle.len(),
                self.transcript_seal.transcript_count,
                "transcript",
            )?;
            for transcript in bundle {
                if transcript.batch_hash != *key || transcript.deltas.is_empty() {
                    return Err(
                        "FASTPQ final witness ordinary identity or delta shape is invalid".into(),
                    );
                }
                delta_count = checked_owned_count(
                    delta_count,
                    transcript.deltas.len(),
                    self.transcript_seal.delta_count,
                    "delta",
                )?;
            }
        }
        if transcript_count != self.transcript_seal.transcript_count
            || delta_count != self.transcript_seal.delta_count
        {
            return Err(
                "FASTPQ final witness occurrence counts differ from the owned inventory".into(),
            );
        }
        Ok(())
    }

    fn verify_final_public_seal(&self, observed: SourceTranscriptSeal) -> Result<(), String> {
        if observed != self.transcript_seal {
            return Err(
                "FASTPQ final witness public content differs from the owned inventory seal".into(),
            );
        }
        Ok(())
    }
}

fn checked_owned_count(total: u64, next: usize, owned: u64, kind: &str) -> Result<u64, String> {
    u64::try_from(next)
        .ok()
        .and_then(|next| total.checked_add(next))
        .filter(|total| *total <= owned)
        .ok_or_else(|| format!("FASTPQ final witness {kind} count exceeds the owned inventory"))
}

#[cfg(test)]
mod tests;
