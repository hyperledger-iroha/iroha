//! The Send signature covers one WHIR record as well as the original FRI
//! proof. Only authenticated payments reach the nested WHIR decoder.

use super::{
    CompactProofV1, FINAL_BYTES, HINT_BYTES, Proof, STATEMENT_BYTES, Statement, Verifier,
    multiproof, unpack_hints, wire,
};
use anyhow::{Context, Result, ensure};
use norito::DecodeLimits;

// The projected transcript and the FRI opening each keep the existing
// 1 MiB field limit. The enclosing signed frame remains capped at 2 MiB.
fn compact(bytes: &[u8], limit: usize) -> Result<CompactProofV1> {
    let n = bytes.len();
    ensure!(
        (1..=limit.min(wire::MAX_FRAME_BYTES)).contains(&n),
        "joint proof length"
    );
    let value: CompactProofV1 = norito::decode_canonical_with_limits(
        bytes,
        DecodeLimits::new(n.min(wire::MAX_FIELD_BYTES), n, n, 4 * n + 4096, 8),
    )?;
    ensure!(
        value.version == 1 && norito::encode_canonical(&value)? == bytes,
        "joint proof encoding"
    );
    Ok(value)
}

impl Verifier {
    // Only the ordered hints and approved geometry determine the start of
    // the opening. The original FRI verifier later checks every hint.
    fn joint_start(&self, transcript: &[u8]) -> Result<usize> {
        let hints = transcript
            .first_chunk::<HINT_BYTES>()
            .context("missing joint hints")?;
        let (indices, _) = unpack_hints(hints)?;
        let layout = self.layout()?;
        let skip = if multiproof::rebuild_final(&self.data.common, &indices) {
            FINAL_BYTES
        } else {
            0
        };
        let tail = layout
            .proof_end
            .checked_sub(layout.prefix + layout.queries + skip)
            .context("joint transcript layout")?;
        Ok(HINT_BYTES + layout.claims().map(|range| range.len()).sum::<usize>() + tail)
    }

    pub(crate) fn attach_joint(&self, original: &[u8], whir: &[u8]) -> Result<Vec<u8>> {
        let mut full = compact(original, self.proof_bytes())?;
        let start = self.joint_start(&full.transcript)?;
        ensure!(
            !whir.is_empty()
                && whir.len() <= wire::MAX_FIELD_BYTES
                && full.transcript.len() == start + STATEMENT_BYTES
                && full.transcript.len() + whir.len() <= wire::MAX_FIELD_BYTES
                && !full.openings.is_empty(),
            "invalid joint payment dimensions"
        );
        full.transcript.splice(start..start, whir.iter().copied());
        let encoded = norito::encode_canonical(&full)?;
        ensure!(
            encoded.len() <= wire::MAX_FRAME_BYTES,
            "oversized joint proof"
        );
        Ok(encoded)
    }

    pub(crate) fn split_joint(&self, signed: &[u8]) -> Result<(Vec<u8>, Vec<u8>)> {
        let mut full = compact(signed, wire::MAX_FRAME_BYTES)?;
        let start = self.joint_start(&full.transcript)?;
        ensure!(
            full.transcript.len() > start + STATEMENT_BYTES
                && full.openings.len() <= self.proof_bytes(),
            "missing or oversized joint opening"
        );
        let end = full.transcript.len() - STATEMENT_BYTES;
        let whir = full.transcript.drain(start..end).collect();
        let original = norito::encode_canonical(&full)?;
        ensure!(
            original.len() <= self.proof_bytes(),
            "oversized inner FRI proof"
        );
        Ok((original, whir))
    }

    pub(crate) fn read_joint(&self, signed: &[u8]) -> Result<(Proof, Statement)> {
        let (inner, opening) = self.split_joint(signed)?;
        let (proof, statement) = self.read(&inner)?;
        proof
            .hiding_requests(&self.data.verifier_only.circuit_digest, &self.data.common)?
            .check(&opening)?;
        Ok((proof, statement))
    }
}
