//! Byte-bearing evidence for the authenticated scheduled PoR route.
//!
//! The signed manifest envelopes are also used for offline conformance tests.
//! Their digest fields alone never authorize a live proof transition.
use super::{PorTracker, PorTrackerError, PorVerdictStats};
use sorafs_car::{
    PorProof,
    por_json::{proof_from_value, proof_to_value},
};
use sorafs_manifest::por::{
    AuditVerdictV1, POR_PROOF_MAX_SAMPLES_V1, PorChallengeV1, PorProofSampleV1, PorProofV1,
};

/// A hex-encoded 4 KiB leaf plus bounded segment, chunk and upper tree siblings.
pub const POR_WITNESS_ROW_MAX_BYTES_V1: usize = 18 * 1024;
/// Maximum canonical witness bundle before base64 encoding.
pub const POR_WITNESSES_MAX_BYTES_V1: usize =
    (POR_WITNESS_ROW_MAX_BYTES_V1 + 1) * POR_PROOF_MAX_SAMPLES_V1 - 1;

/// Evidence and trusted context assembled by authenticated ingress. Only the
/// witness bytes come from the request. Resolve the remaining fields against
/// the approved finalized pin and the ingress clock.
#[derive(Debug)]
pub struct ScheduledPorEvidenceV1 {
    /// Manifest digest of the approved finalized pin.
    pub manifest_digest: [u8; 32],
    /// PoR root of that pin.
    pub por_root: [u8; 32],
    /// Payload length committed by that pin.
    pub content_length: u64,
    /// Server-observed Unix seconds at receipt.
    pub received_at: u64,
    /// Canonical CAR witness rows in the exact signed sample order.
    pub witnesses: Vec<u8>,
}

fn claim(witness: &PorProof) -> PorProofSampleV1 {
    PorProofSampleV1 {
        sample_index: witness.leaf_index_flat,
        chunk_offset: witness.chunk_offset,
        chunk_size: witness.chunk_length,
        chunk_digest: witness.chunk_digest,
        leaf_digest: witness.leaf_digest,
    }
}

fn invalid(reason: &'static str) -> PorTrackerError {
    PorTrackerError::InvalidWitness(reason)
}

/// Build the canonical rows and signed sample fields **before** signing a
/// provider proof. The signed path authenticates the first chunk through its
/// branch to the common root. Each row carries its own complete CAR path.
pub fn prepare_scheduled_por_witnesses_v1(
    proof: &mut PorProofV1,
    witnesses: &[PorProof],
    root: &[u8; 32],
) -> Result<Vec<u8>, PorTrackerError> {
    if witnesses.is_empty() || witnesses.len() > POR_PROOF_MAX_SAMPLES_V1 || *root == [0; 32] {
        return Err(invalid("invalid witness count or empty root"));
    }
    let mut rows = Vec::new();
    for witness in witnesses {
        if !witness.verify(root) {
            return Err(invalid("CAR witness does not verify against the pin"));
        }
        let row = norito::json::to_vec(&proof_to_value(witness))
            .map_err(|_| invalid("cannot encode CAR witness"))?;
        if row.len() > POR_WITNESS_ROW_MAX_BYTES_V1 {
            return Err(invalid("oversized CAR witness"));
        }
        if !rows.is_empty() {
            rows.push(b'\n');
        }
        rows.extend_from_slice(&row);
    }
    proof.samples = witnesses.iter().map(claim).collect();
    proof.auth_path.clone_from(&witnesses[0].chunk_merkle_path);
    proof.auth_path.push(*root);
    Ok(rows)
}

impl ScheduledPorEvidenceV1 {
    pub(crate) fn verify(&self, proof: &PorProofV1) -> Result<(), PorTrackerError> {
        if self.manifest_digest != proof.manifest_digest
            || self.por_root == [0; 32]
            || self.content_length == 0
            || proof.samples.is_empty()
            || proof.samples.len() > POR_PROOF_MAX_SAMPLES_V1
            || self.witnesses.len() > POR_WITNESSES_MAX_BYTES_V1
        {
            return Err(invalid("invalid pin binding, witness size or count"));
        }
        let mut rows = self.witnesses.split(|byte| *byte == b'\n');
        for (index, sample) in proof.samples.iter().enumerate() {
            let row = rows
                .next()
                .filter(|row| !row.is_empty() && row.len() <= POR_WITNESS_ROW_MAX_BYTES_V1)
                .ok_or_else(|| invalid("missing or oversized CAR witness"))?;
            let value =
                norito::json::from_slice(row).map_err(|_| invalid("invalid CAR witness JSON"))?;
            let witness = proof_from_value(&value).map_err(|_| invalid("invalid CAR witness"))?;
            let canonical = norito::json::to_vec(&proof_to_value(&witness))
                .map_err(|_| invalid("cannot encode CAR witness"))?;
            if canonical != row
                || witness.payload_len != self.content_length
                || *sample != claim(&witness)
                || !witness.verify(&self.por_root)
            {
                return Err(invalid(
                    "CAR witness does not match the signed sample and approved pin",
                ));
            }
            if index == 0
                && !proof.auth_path.iter().eq(witness
                    .chunk_merkle_path
                    .iter()
                    .chain(std::iter::once(&self.por_root)))
            {
                return Err(invalid(
                    "signed authentication path differs from the CAR branch",
                ));
            }
        }
        if rows.next().is_some() {
            return Err(invalid("unexpected extra CAR witnesses"));
        }
        Ok(())
    }
}

/// Check self-contained fixture metadata in an isolated tracker. Neither a
/// production checkpoint nor a reputation or repair outbox is reachable here.
/// Returned statistics describe the supplied verdict's claims only.
pub fn inspect_por_metadata_v1(
    challenge: &PorChallengeV1,
    proof: &PorProofV1,
    verdict: Option<&AuditVerdictV1>,
) -> Result<Option<PorVerdictStats>, PorTrackerError> {
    let tracker = PorTracker::default();
    tracker.record_challenge(challenge)?;
    tracker.record_proof(proof, &proof.signature.public_key)?;
    verdict
        .map(|verdict| {
            let keys = verdict
                .auditor_signatures
                .iter()
                .map(|sig| sig.public_key.clone())
                .collect::<Vec<_>>();
            tracker
                .record_verdict_durable(verdict, &keys, 1)
                .map(|decision| decision.stats)
        })
        .transpose()
}

#[cfg(test)]
pub(crate) fn sample_witnessed_proof(
    challenge: &PorChallengeV1,
) -> (PorProofV1, ScheduledPorEvidenceV1) {
    use super::test_support::{resign_sample_proof, sample_proof};
    let mut proof = sample_proof(challenge);
    let payload = vec![0x5a; sorafs_car::POR_LEAF_SIZE * 64 + 13];
    let mut store = sorafs_car::ChunkStore::new();
    store.ingest_bytes(&payload).unwrap();
    let tree = store.por_tree();
    let witnesses = challenge
        .sample_indices
        .iter()
        .map(|&index| {
            let index = usize::try_from(index).unwrap();
            let (chunk, segment, leaf) = tree.leaf_path(index).unwrap();
            tree.try_prove_leaf(chunk, segment, leaf, &payload)
                .unwrap()
                .unwrap()
        })
        .collect::<Vec<_>>();
    let evidence = ScheduledPorEvidenceV1 {
        manifest_digest: challenge.manifest_digest,
        por_root: *tree.root(),
        content_length: payload.len() as u64,
        received_at: challenge.deadline_at,
        witnesses: prepare_scheduled_por_witnesses_v1(&mut proof, &witnesses, tree.root()).unwrap(),
    };
    resign_sample_proof(&mut proof);
    (proof, evidence)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        NodeHandle,
        config::StorageConfig,
        por::{PorMutationDispositionV1, test_support::*},
    };

    #[test]
    fn complete_rows_bind_signed_claims_pin_and_actual_leaf_bytes() {
        let (proof, mut evidence) = sample_witnessed_proof(&sample_challenge());
        evidence.verify(&proof).unwrap();
        let bytes = std::mem::take(&mut evidence.witnesses);
        assert!(evidence.verify(&proof).is_err());
        let split = bytes.iter().position(|&byte| byte == b'\n').unwrap();
        evidence.witnesses = bytes[..split].to_vec();
        assert!(evidence.verify(&proof).is_err());
        evidence.witnesses = [&bytes[split + 1..], b"\n", &bytes[..split]].concat();
        assert!(evidence.verify(&proof).is_err());
        evidence.witnesses = bytes.clone();
        evidence.witnesses.push(b'\n');
        assert!(evidence.verify(&proof).is_err());
        evidence.witnesses = bytes.clone();
        let last = norito::json::from_slice(&bytes[split + 1..]).unwrap();
        let mut altered = proof_from_value(&last).unwrap();
        altered.leaf_bytes[0] ^= 1;
        evidence.witnesses.truncate(split + 1);
        evidence
            .witnesses
            .extend(norito::json::to_vec(&proof_to_value(&altered)).unwrap());
        assert!(evidence.verify(&proof).is_err());
        evidence.witnesses = bytes;
        evidence.por_root[0] ^= 1;
        assert!(evidence.verify(&proof).is_err());
        evidence.por_root[0] ^= 1;
        evidence.content_length += 1;
        assert!(evidence.verify(&proof).is_err());
        evidence.content_length -= 1;
        evidence.manifest_digest[0] ^= 1;
        assert!(evidence.verify(&proof).is_err());
        evidence.manifest_digest[0] ^= 1;
        for mutate in [
            |p: &mut PorProofV1| p.samples[1].sample_index ^= 1,
            |p: &mut PorProofV1| p.samples[1].leaf_digest[0] ^= 1,
            |p: &mut PorProofV1| p.samples[1].chunk_digest[0] ^= 1,
            |p: &mut PorProofV1| p.samples[1].chunk_offset ^= 1,
            |p: &mut PorProofV1| p.samples[1].chunk_size ^= 1,
            |p: &mut PorProofV1| p.auth_path[0][0] ^= 1,
        ] {
            let mut substituted = proof.clone();
            mutate(&mut substituted);
            resign_sample_proof(&mut substituted);
            assert!(evidence.verify(&substituted).is_err());
        }
    }

    #[test]
    fn digest_only_and_backdated_claims_never_unlock_a_success_verdict() {
        let challenge = sample_challenge();
        let (proof, mut evidence) = sample_witnessed_proof(&challenge);
        let verdict = sample_verdict(&challenge, proof.proof_digest());
        let temp = tempfile::tempdir().unwrap();
        let cfg = StorageConfig::builder()
            .enabled(true)
            .data_dir(temp.path().canonicalize().unwrap().join("storage"))
            .build();
        let node = NodeHandle::new(cfg.clone());
        node.record_por_challenge_with_authority_update(&challenge)
            .unwrap();
        let initial = node.por_status_authority_snapshot().unwrap();
        let key = sample_provider_key();
        let bytes = std::mem::take(&mut evidence.witnesses);
        let err = node
            .record_por_proof_with_authority_update(&proof, &key, &evidence)
            .unwrap_err();
        assert_eq!(err.disposition(), PorMutationDispositionV1::NoMutation);
        evidence.witnesses = bytes;
        evidence.received_at += 1;
        let err = node
            .record_por_proof_with_authority_update(&proof, &key, &evidence)
            .unwrap_err();
        assert!(matches!(
            err.into_tracker_error(),
            PorTrackerError::ProofOutsideChallengeWindow { .. }
        ));
        assert!(
            node.record_por_verdict_with_authority_update(&verdict, &sample_auditor_keys(), 1)
                .is_err()
        );
        assert_eq!(node.por_status_authority_snapshot().unwrap(), initial);
        evidence.received_at = proof.submitted_at;
        let update = node
            .record_por_proof_with_authority_update(&proof, &key, &evidence)
            .unwrap();
        drop(node);
        let node = NodeHandle::new(cfg);
        evidence.received_at = challenge.deadline_at + 1;
        assert_eq!(
            node.record_por_proof_with_authority_update(&proof, &key, &evidence)
                .unwrap(),
            update
        );
        node.record_por_verdict_with_authority_update(&verdict, &sample_auditor_keys(), 1)
            .unwrap();
    }

    #[test]
    fn offline_metadata_check_is_disjoint_from_witnessed_admission() {
        let challenge = sample_challenge();
        let proof = sample_proof(&challenge);
        let verdict = sample_verdict(&challenge, proof.proof_digest());
        let claimed = inspect_por_metadata_v1(&challenge, &proof, Some(&verdict))
            .unwrap()
            .unwrap();
        assert_eq!(claimed.success_samples, u64::from(challenge.sample_count));
        let tracker = PorTracker::default();
        let mut checkpoint = tracker.checkpoint();
        checkpoint.witnessed_admission = 0;
        assert!(matches!(
            tracker.restore_checkpoint(checkpoint),
            Err(PorTrackerError::InvalidCheckpoint(_))
        ));
    }
}
