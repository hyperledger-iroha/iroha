//! Auditor-approved relay epochs. Live telemetry never constitutes payout authority.
use super::{AccountId, Digest32, RelayEpochMetricsV1, RelayId};
use iroha_crypto::{KeyPair, PublicKey, Signature};
use iroha_data_model::NetworkId;
use iroha_data_model::soranet::incentives::{RelayBandwidthProofV1, RelayComplianceStatusV1};
use iroha_model_base::metadata::Metadata;
use norito::derive::{JsonDeserialize, JsonSerialize, NoritoDeserialize, NoritoSerialize};
use thiserror::Error;

/// Maximum complete canonical reward artifact, including all measurement signatures.
pub const MAX_FINALIZED_EPOCH_BYTES: usize = 64 * 1024 * 1024;
const MAX_MEASUREMENTS: usize = 65_536;
const MAX_VERIFIERS: usize = 64;

/// Trust inputs pinned independently of an epoch report in the approved reward configuration.
#[derive(Debug, Clone, JsonSerialize, JsonDeserialize, NoritoSerialize, NoritoDeserialize)]
pub struct RelayEpochPolicyV1 {
    /// Chain on which the budget is approved.
    pub chain_id: String,
    /// Exact genesis lineage, independently of the human-assigned chain identifier.
    pub network_id: NetworkId,
    /// Width of one Unix-aligned epoch in seconds.
    pub epoch_secs: u64,
    /// Public key of the independent auditor attesting completeness, uptime and compliance.
    pub auditor: PublicKey,
    /// Accounts independently authorized to attest individual bandwidth measurements.
    pub measurement_verifiers: Vec<AccountId>,
    /// Exact number of distinct signed flows expected from each verifier per relay and epoch.
    pub measurements_per_verifier: u32,
}

impl RelayEpochPolicyV1 {
    /// Reject unusable or overlapping auditor and measurement authorities.
    pub fn validate(&self) -> Result<(), EpochError> {
        if self.chain_id.trim().is_empty()
            || self.epoch_secs == 0
            || !(1..=MAX_VERIFIERS).contains(&self.measurement_verifiers.len())
            || self.measurements_per_verifier == 0
            || self.measurements_per_verifier as usize
                > MAX_MEASUREMENTS / self.measurement_verifiers.len()
            || self
                .measurement_verifiers
                .iter()
                .enumerate()
                .any(|(i, id)| {
                    self.measurement_verifiers[..i].contains(id)
                        || id.single_key_algorithm().is_err()
                        || id.bind_signer_key(&self.auditor).is_ok()
                })
        {
            return Err(EpochError::Trust);
        }
        Ok(())
    }
}

/// Independent auditor input. The caller supplies actual signed proofs, never byte totals.
#[derive(Debug, Clone, JsonDeserialize, JsonSerialize, NoritoSerialize, NoritoDeserialize)]
pub struct RelayEpochEvidenceV1 {
    /// Relay being audited.
    pub relay_id: RelayId,
    /// Unix-aligned epoch number.
    pub epoch: u32,
    /// Independently observed uptime within the epoch.
    pub uptime_seconds: u64,
    /// Compliance verdict from the auditor.
    pub compliance: RelayComplianceStatusV1,
    /// All signed measurement records for this relay and epoch.
    pub proofs: Vec<RelayBandwidthProofV1>,
}

#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_orchestrator::incentives::RelayEpochStatementV1")]
struct RelayEpochStatementV1 {
    chain_id: String,
    network_id: NetworkId,
    budget_approval_id: Digest32,
    epoch_secs: u64,
    finalized_at_unix: u64,
    evidence: RelayEpochEvidenceV1,
}

/// Canonical signed settlement input. Decoding alone confers no authority.
#[derive(Debug, Clone, NoritoSerialize, NoritoDeserialize, norito::NoritoSchema)]
#[norito_schema(name = "sorafs_orchestrator::incentives::FinalizedRelayEpochV1")]
pub struct FinalizedRelayEpochV1 {
    statement: RelayEpochStatementV1,
    signature: Signature,
}

/// Report verification failures are fatal before any reward calculation.
#[derive(Debug, Error)]
pub enum EpochError {
    /// Missing, inconsistent or unauthorized policy.
    #[error("invalid relay epoch trust policy, auditor, chain or budget")]
    Trust,
    /// Invalid relay binding.
    #[error("reward evidence and bond must refer to the same relay")]
    Relay,
    /// Invalid temporal binding.
    #[error("epoch is still open or its time bounds or uptime are invalid")]
    Window,
    /// Missing, duplicate, disordered, out-of-window or untrusted measurements.
    #[error("invalid signed measurement set for the finalized relay epoch")]
    Measurements,
    /// Invalid evidence owner signature.
    #[error("invalid relay epoch auditor signature")]
    Signature,
    /// Invalid wire encoding or resource bounds.
    #[error("invalid or oversized canonical finalized relay epoch")]
    Encoding,
}

impl RelayEpochStatementV1 {
    fn digest(&self) -> Result<Digest32, EpochError> {
        if norito::canonical_frame_len(self).map_err(|_| EpochError::Encoding)?
            > MAX_FINALIZED_EPOCH_BYTES
        {
            return Err(EpochError::Encoding);
        }
        let wire = norito::encode_canonical(self).map_err(|_| EpochError::Encoding)?;
        Ok(blake3::derive_key(
            "iroha.soranet.finalized-reward-epoch.v1",
            &wire,
        ))
    }

    fn metrics(
        &self,
        policy: &RelayEpochPolicyV1,
        now: u64,
    ) -> Result<RelayEpochMetricsV1, EpochError> {
        let data = &self.evidence;
        // The SRCv2 relay identifier is its raw Ed25519 public key.
        if data.relay_id == [0; 32]
            || policy
                .auditor
                .try_to_bytes()
                .map_err(|_| EpochError::Trust)?
                .1
                == data.relay_id
        {
            return Err(EpochError::Trust);
        }
        let start = u64::from(data.epoch)
            .checked_mul(self.epoch_secs)
            .ok_or(EpochError::Window)?;
        let end = start
            .checked_add(self.epoch_secs)
            .ok_or(EpochError::Window)?;
        if self.finalized_at_unix < end
            || self.finalized_at_unix > now
            || data.uptime_seconds > self.epoch_secs
        {
            return Err(EpochError::Window);
        }
        // The expected total and allocation come from the independently pinned schedule.
        // A valid signature over a subset of the epoch cannot satisfy it.
        let per_verifier = policy.measurements_per_verifier as usize;
        if data.proofs.len() != policy.measurement_verifiers.len() * per_verifier {
            return Err(EpochError::Measurements);
        }
        let mut remaining = [per_verifier; MAX_VERIFIERS];
        let mut ids = Vec::with_capacity(data.proofs.len());
        let mut bytes = 0u128;
        let mut confidence = 1_000u16;
        for proof in &data.proofs {
            let index = policy
                .measurement_verifiers
                .iter()
                .position(|account| account == &proof.verifier_id)
                .ok_or(EpochError::Measurements)?;
            remaining[index] = remaining[index]
                .checked_sub(1)
                .ok_or(EpochError::Measurements)?;
            if proof.relay_id != data.relay_id
                || proof.epoch != data.epoch
                || !(start..end).contains(&proof.issued_at_unix)
                || ids
                    .last()
                    .is_some_and(|previous| *previous >= proof.measurement_id)
                || proof.confidence.sample_count == 0
                || !(1..=1_000).contains(&proof.confidence.confidence_per_mille)
                || proof
                    .verifier_key()
                    .map_err(|_| EpochError::Measurements)?
                    .try_to_bytes()
                    .map_err(|_| EpochError::Measurements)?
                    .1
                    == data.relay_id
                || proof.verify_signature().is_err()
            {
                return Err(EpochError::Measurements);
            }
            ids.push(proof.measurement_id);
            bytes = bytes
                .checked_add(proof.verified_bytes)
                .ok_or(EpochError::Measurements)?;
            confidence = confidence.min(proof.confidence.confidence_per_mille);
        }
        Ok(RelayEpochMetricsV1 {
            relay_id: data.relay_id,
            epoch: data.epoch,
            uptime_seconds: data.uptime_seconds,
            scheduled_uptime_seconds: self.epoch_secs,
            verified_bandwidth_bytes: bytes,
            compliance: data.compliance,
            reward_score: 0,
            confidence_floor_per_mille: confidence,
            measurement_ids: ids,
            metadata: Metadata::default(),
        })
    }
}

impl FinalizedRelayEpochV1 {
    /// Close one epoch after independently reviewing completeness, uptime and compliance.
    /// The configured auditor must sign and all measurements must verify.
    pub fn finalize(
        policy: &RelayEpochPolicyV1,
        budget_approval_id: Digest32,
        mut evidence: RelayEpochEvidenceV1,
        auditor: &KeyPair,
        now: u64,
    ) -> Result<Self, EpochError> {
        policy.validate()?;
        if auditor.public_key() != &policy.auditor || budget_approval_id == [0; 32] {
            return Err(EpochError::Trust);
        }
        evidence
            .proofs
            .sort_unstable_by_key(|proof| proof.measurement_id);
        let statement = RelayEpochStatementV1 {
            chain_id: policy.chain_id.clone(),
            network_id: policy.network_id,
            epoch_secs: policy.epoch_secs,
            budget_approval_id,
            finalized_at_unix: now,
            evidence,
        };
        statement.metrics(policy, now)?;
        let signature = Signature::try_new(auditor.private_key(), &statement.digest()?)
            .map_err(|_| EpochError::Signature)?;
        let report = Self {
            statement,
            signature,
        };
        if norito::canonical_frame_len(&report).map_err(|_| EpochError::Encoding)?
            > MAX_FINALIZED_EPOCH_BYTES
        {
            return Err(EpochError::Encoding);
        }
        Ok(report)
    }

    /// Claimed relay and epoch for routing and deduplication only.
    #[must_use]
    pub fn key(&self) -> (RelayId, u32) {
        (
            self.statement.evidence.relay_id,
            self.statement.evidence.epoch,
        )
    }

    /// Authenticate the complete report and recompute all scored measurement inputs.
    pub fn verify(
        &self,
        policy: &RelayEpochPolicyV1,
        budget: Digest32,
        now: u64,
    ) -> Result<(RelayEpochMetricsV1, Digest32), EpochError> {
        policy.validate()?;
        if budget == [0; 32]
            || self.statement.budget_approval_id != budget
            || self.statement.network_id != policy.network_id
            || self.statement.chain_id != policy.chain_id
            || self.statement.epoch_secs != policy.epoch_secs
        {
            return Err(EpochError::Trust);
        }
        let digest = self.statement.digest()?;
        self.signature
            .verify(&policy.auditor, &digest)
            .map_err(|_| EpochError::Signature)?;
        Ok((self.statement.metrics(policy, now)?, digest))
    }
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;
    use iroha_crypto::Algorithm;
    use iroha_data_model::soranet::incentives::{
        BandwidthConfidenceV1, RelayBandwidthProofPayloadV1,
    };

    pub(crate) fn key(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed; 32], Algorithm::Ed25519).unwrap()
    }

    pub(crate) fn policy() -> RelayEpochPolicyV1 {
        RelayEpochPolicyV1 {
            chain_id: "test-chain".to_string(),
            network_id: NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
                iroha_crypto::Hash::new(b"test-rewards-genesis"),
            )),
            epoch_secs: 3_600,
            auditor: key(40).public_key().clone(),
            measurement_verifiers: vec![AccountId::new(key(41).public_key().clone())],
            measurements_per_verifier: 1,
        }
    }

    pub(crate) fn evidence(
        relay_id: RelayId,
        epoch: u32,
        bandwidth: u128,
        measurement: u8,
    ) -> RelayEpochEvidenceV1 {
        let verifier = key(41);
        let proof = RelayBandwidthProofV1::try_sign(
            RelayBandwidthProofPayloadV1 {
                relay_id,
                measurement_id: [measurement; 32],
                epoch,
                verified_bytes: bandwidth,
                verifier_id: AccountId::new(verifier.public_key().clone()),
                issued_at_unix: u64::from(epoch) * 3_600,
                confidence: BandwidthConfidenceV1 {
                    sample_count: 8,
                    jitter_p95_ms: 10,
                    confidence_per_mille: 970,
                },
                metadata: Metadata::default(),
            },
            verifier.private_key(),
        )
        .unwrap();
        RelayEpochEvidenceV1 {
            relay_id,
            epoch,
            uptime_seconds: 3_600,
            compliance: RelayComplianceStatusV1::Clean,
            proofs: vec![proof],
        }
    }

    pub(crate) fn report(
        relay_id: RelayId,
        epoch: u32,
        bandwidth: u128,
        budget: Digest32,
    ) -> FinalizedRelayEpochV1 {
        FinalizedRelayEpochV1::finalize(
            &policy(),
            budget,
            evidence(relay_id, epoch, bandwidth, 1),
            &key(40),
            (u64::from(epoch) + 1) * 3_600,
        )
        .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::{fixtures::*, *};

    #[test]
    fn closed_epoch_is_canonical_and_measurement_order_independent() {
        let mut schedule = policy();
        schedule.measurements_per_verifier = 2;
        let mut data = evidence([1; 32], 1, 1_000, 2);
        data.proofs.extend(evidence([1; 32], 1, 234, 1).proofs);
        let close = |data| {
            FinalizedRelayEpochV1::finalize(&schedule, [9; 32], data, &key(40), 7_200).unwrap()
        };
        let first = close(data.clone());
        data.proofs.reverse();
        let second = close(data);
        let wire = norito::encode_canonical(&first).unwrap();
        assert_eq!(wire, norito::encode_canonical(&second).unwrap());
        let decoded: FinalizedRelayEpochV1 = norito::decode_canonical(&wire).unwrap();
        let (metrics, _) = decoded.verify(&schedule, [9; 32], 7_200).unwrap();
        assert_eq!(metrics.verified_bandwidth_bytes, 1_234);
        assert_eq!(metrics.measurement_ids, [[1; 32], [2; 32]]);
        assert_eq!(metrics.confidence_floor_per_mille, 970);
        assert_eq!(decoded.key(), ([1; 32], 1));
        assert!(
            norito::decode_canonical::<FinalizedRelayEpochV1>(
                &norito::encode_canonical(&metrics).unwrap()
            )
            .is_err()
        );
        let mut trailing = wire;
        trailing.push(0);
        assert!(norito::decode_canonical::<FinalizedRelayEpochV1>(&trailing).is_err());
    }

    #[test]
    fn exact_verifier_schedule_rules_out_omissions_and_substitution() {
        let mut schedule = policy();
        let mut data = evidence([2; 32], 3, 500, 1);
        let subset = report([2; 32], 3, 500, [9; 32]);
        let other = key(44);
        let account = AccountId::new(other.public_key().clone());
        schedule.measurement_verifiers.push(account.clone());
        let close = |e| FinalizedRelayEpochV1::finalize(&schedule, [9; 32], e, &key(40), 14_400);
        assert!(close(data.clone()).is_err());
        assert!(subset.verify(&schedule, [9; 32], 14_400).is_err());
        data.proofs.extend(evidence([2; 32], 3, 500, 2).proofs);
        assert!(close(data.clone()).is_err());
        let mut payload = data.proofs[1].payload();
        payload.verifier_id = account;
        data.proofs[1] = RelayBandwidthProofV1::try_sign(payload, other.private_key()).unwrap();
        close(data)
            .unwrap()
            .verify(&schedule, [9; 32], 14_400)
            .unwrap();
        schedule.measurements_per_verifier = 0;
        assert!(schedule.validate().is_err());
        schedule.measurements_per_verifier = u32::MAX;
        assert!(schedule.validate().is_err());
    }

    #[test]
    fn finality_requires_pinned_authorities_closed_window_and_exact_approval() {
        let mut epoch = report([2; 32], 3, 500, [9; 32]);
        let mut trust = policy();
        assert!(epoch.verify(&trust, [8; 32], 14_400).is_err());
        assert!(epoch.verify(&trust, [9; 32], 14_399).is_err());
        trust.network_id =
            NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
                iroha_crypto::Hash::new(b"different-genesis"),
            ));
        assert!(epoch.verify(&trust, [9; 32], 14_400).is_err());
        trust = policy();
        trust.chain_id = "different-chain".into();
        assert!(epoch.verify(&trust, [9; 32], 14_400).is_err());
        trust = policy();
        trust.auditor = key(43).public_key().clone();
        assert!(matches!(
            epoch.verify(&trust, [9; 32], 14_400),
            Err(EpochError::Signature)
        ));
        trust.auditor = key(41).public_key().clone();
        assert!(trust.validate().is_err());
        trust = policy();
        trust.measurement_verifiers = vec![AccountId::new(key(43).public_key().clone())];
        assert!(matches!(
            epoch.verify(&trust, [9; 32], 14_400),
            Err(EpochError::Measurements)
        ));
        epoch.statement.evidence.uptime_seconds -= 1;
        assert!(matches!(
            epoch.verify(&policy(), [9; 32], 14_400),
            Err(EpochError::Signature)
        ));
    }

    #[test]
    fn auditor_cannot_finalize_partial_duplicate_tampered_or_overflowing_evidence() {
        let close =
            |data| FinalizedRelayEpochV1::finalize(&policy(), [9; 32], data, &key(40), 7_200);
        for signer in [key(40), key(41)] {
            let relay = signer
                .public_key()
                .try_to_bytes()
                .unwrap()
                .1
                .try_into()
                .unwrap();
            assert!(close(evidence(relay, 1, 10, 1)).is_err());
        }
        let sample = evidence([1; 32], 1, 10, 1);
        assert!(
            FinalizedRelayEpochV1::finalize(&policy(), [9; 32], sample.clone(), &key(40), 7_199)
                .is_err()
        );
        assert!(
            FinalizedRelayEpochV1::finalize(&policy(), [9; 32], sample.clone(), &key(42), 7_200)
                .is_err()
        );
        let mut data = sample.clone();
        data.proofs.clear();
        assert!(close(data).is_err());
        let mut data = sample.clone();
        data.proofs.extend(sample.proofs.clone());
        let mut pair = policy();
        pair.measurements_per_verifier = 2;
        let close_pair =
            |data| FinalizedRelayEpochV1::finalize(&pair, [9; 32], data, &key(40), 7_200);
        assert!(close_pair(data).is_err());
        let mut data = sample.clone();
        data.proofs[0].verified_bytes += 1;
        assert!(close(data).is_err());
        let mut data = sample.clone();
        data.proofs
            .extend(evidence([1; 32], 1, u128::MAX, 2).proofs);
        assert!(close_pair(data).is_err());
        let mut data = sample.clone();
        data.relay_id = [2; 32];
        assert!(close(data).is_err());
        let mut data = sample.clone();
        data.epoch = 0;
        assert!(close(data).is_err());
        let mut data = sample;
        data.uptime_seconds = 3_601;
        assert!(close(data).is_err());
    }
}
