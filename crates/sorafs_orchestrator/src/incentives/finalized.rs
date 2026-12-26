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
const MAX_MISSED_REASON_BYTES: usize = 256;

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
    /// Lowest confidence that a verifier may sign for a usable measurement (`1‒1000` per mille).
    pub measurement_confidence_floor_per_mille: u16,
    /// Lowest payable share of scheduled measurements with a usable proof (`1‒1000` per mille).
    pub verified_share_floor_per_mille: u16,
}

impl RelayEpochPolicyV1 {
    /// Reject unusable or overlapping auditor and measurement authorities.
    pub fn validate(&self) -> Result<(), EpochError> {
        if self.chain_id.trim().is_empty()
            || self.epoch_secs == 0
            || !(1..=MAX_VERIFIERS).contains(&self.measurement_verifiers.len())
            || self.measurements_per_verifier == 0
            || !(1..=1_000).contains(&self.measurement_confidence_floor_per_mille)
            || !(1..=1_000).contains(&self.verified_share_floor_per_mille)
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

    /// Measurements scheduled for one relay and epoch. `validate` bounds the product.
    pub(super) fn scheduled_measurements(&self) -> usize {
        self.measurement_verifiers.len() * self.measurements_per_verifier as usize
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
    /// Scheduled measurements that produced no usable proof, one entry per affected verifier.
    pub missed: Vec<MissedMeasurementsV1>,
}

/// Scheduled measurements the auditor signs for as missing. They count as zero bytes.
#[derive(
    Debug, Clone, PartialEq, Eq, JsonDeserialize, JsonSerialize, NoritoSerialize, NoritoDeserialize,
)]
pub struct MissedMeasurementsV1 {
    /// Verifier whose scheduled measurements are missing.
    pub verifier_id: AccountId,
    /// Number of scheduled measurements without a usable proof.
    pub count: u32,
    /// Why they are missing (1‒256 bytes).
    pub reason: String,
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
    /// The payout calculation left the supported numeric range.
    #[error("relay reward calculation failed: {0}")]
    Calculation(#[from] soranet_incentives::RelayIncentiveError),
    /// Missing, duplicate, disordered, out-of-window or untrusted measurements.
    #[error("invalid signed measurement set for the finalized relay epoch")]
    Measurements,
    /// The verifier signed less confidence than the approved policy requires.
    #[error(
        "a measurement is below the approved confidence floor; leave it out and list it as missed"
    )]
    MeasurementConfidence,
    /// Invalid evidence owner signature.
    #[error("invalid relay epoch auditor signature")]
    Signature,
    /// Invalid wire encoding or resource bounds.
    #[error("invalid or oversized canonical finalized relay epoch")]
    Encoding,
}

/// Measurements that satisfy the pinned schedule, before the bandwidth target is applied.
struct CheckedMeasurements {
    ids: Vec<[u8; 32]>,
    // Saturating totals in roster order. Each is capped before use.
    bytes_by_verifier: Vec<u128>,
    // Zero without proofs.
    lowest_confidence_per_mille: u16,
}

impl CheckedMeasurements {
    /// Sum the verified bytes, capping each verifier at its equal share of the target.
    /// One verifier cannot stand in for the others or push the epoch out of range.
    fn verified_bytes(&self, target: u128) -> u128 {
        let verifiers = self.bytes_by_verifier.len() as u128;
        self.bytes_by_verifier
            .iter()
            .zip(0_u128..)
            .map(|(bytes, index)| {
                // The remainder goes to the first roster entries, so the shares sum to the target.
                let share = target / verifiers + u128::from(index < target % verifiers);
                (*bytes).min(share)
            })
            .sum()
    }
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

    fn check(
        &self,
        policy: &RelayEpochPolicyV1,
        now: u64,
    ) -> Result<CheckedMeasurements, EpochError> {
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
        // The expected total and allocation come from the independently pinned schedule. Each
        // scheduled measurement needs a proof or an explicit, signed statement that it is missing.
        let roster = policy.measurement_verifiers.len();
        if data.proofs.len() > policy.scheduled_measurements() {
            return Err(EpochError::Measurements);
        }
        let mut remaining = vec![policy.measurements_per_verifier; roster];
        let mut previous = None;
        for entry in &data.missed {
            let index = policy
                .measurement_verifiers
                .iter()
                .position(|account| account == &entry.verifier_id)
                .ok_or(EpochError::Measurements)?;
            // Roster order makes the statement canonical and rules out a repeated verifier.
            if previous.is_some_and(|last| last >= index)
                || entry.count == 0
                || entry.reason.trim().is_empty()
                || entry.reason.len() > MAX_MISSED_REASON_BYTES
            {
                return Err(EpochError::Measurements);
            }
            previous = Some(index);
            remaining[index] = remaining[index]
                .checked_sub(entry.count)
                .ok_or(EpochError::Measurements)?;
        }
        let mut ids: Vec<[u8; 32]> = Vec::with_capacity(data.proofs.len());
        let mut bytes_by_verifier = vec![0_u128; roster];
        let mut lowest_confidence = None;
        for proof in &data.proofs {
            let index = policy
                .measurement_verifiers
                .iter()
                .position(|account| account == &proof.verifier_id)
                .ok_or(EpochError::Measurements)?;
            remaining[index] = remaining[index]
                .checked_sub(1)
                .ok_or(EpochError::Measurements)?;
            if proof.network_id != self.network_id
                || proof.relay_id != data.relay_id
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
            let confidence = proof.confidence.confidence_per_mille;
            if confidence < policy.measurement_confidence_floor_per_mille {
                return Err(EpochError::MeasurementConfidence);
            }
            lowest_confidence =
                Some(lowest_confidence.map_or(confidence, |c: u16| c.min(confidence)));
            ids.push(proof.measurement_id);
            bytes_by_verifier[index] =
                bytes_by_verifier[index].saturating_add(proof.verified_bytes);
        }
        if remaining.iter().any(|count| *count != 0) {
            return Err(EpochError::Measurements);
        }
        Ok(CheckedMeasurements {
            ids,
            bytes_by_verifier,
            lowest_confidence_per_mille: lowest_confidence.unwrap_or(0),
        })
    }

    fn metrics(
        &self,
        policy: &RelayEpochPolicyV1,
        bandwidth_target_bytes: u128,
        now: u64,
    ) -> Result<RelayEpochMetricsV1, EpochError> {
        let checked = self.check(policy, now)?;
        Ok(RelayEpochMetricsV1 {
            relay_id: self.evidence.relay_id,
            epoch: self.evidence.epoch,
            uptime_seconds: self.evidence.uptime_seconds,
            scheduled_uptime_seconds: self.epoch_secs,
            verified_bandwidth_bytes: checked.verified_bytes(bandwidth_target_bytes),
            compliance: self.evidence.compliance,
            reward_score: 0,
            confidence_floor_per_mille: checked.lowest_confidence_per_mille,
            measurement_ids: checked.ids,
            metadata: Metadata::default(),
        })
    }
}

impl FinalizedRelayEpochV1 {
    /// Close one epoch after independently reviewing completeness, uptime and compliance.
    /// The configured auditor must sign, all measurements must verify and every scheduled
    /// measurement without a proof must be listed as missed.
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
        evidence.missed.sort_by_key(|entry| {
            policy
                .measurement_verifiers
                .iter()
                .position(|account| account == &entry.verifier_id)
        });
        let statement = RelayEpochStatementV1 {
            chain_id: policy.chain_id.clone(),
            network_id: policy.network_id,
            epoch_secs: policy.epoch_secs,
            budget_approval_id,
            finalized_at_unix: now,
            evidence,
        };
        statement.check(policy, now)?;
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

    /// Reviewed evidence. Authenticate it with [`Self::verify`] before relying on it.
    #[must_use]
    pub fn evidence(&self) -> &RelayEpochEvidenceV1 {
        &self.statement.evidence
    }

    /// Authenticate the complete report and recompute all scored measurement inputs.
    /// `bandwidth_target_bytes` is the approved target that bounds each verifier's share.
    pub fn verify(
        &self,
        policy: &RelayEpochPolicyV1,
        bandwidth_target_bytes: u128,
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
        Ok((
            self.statement
                .metrics(policy, bandwidth_target_bytes, now)?,
            digest,
        ))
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
            measurement_confidence_floor_per_mille: 900,
            verified_share_floor_per_mille: 500,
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
                network_id: policy().network_id,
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
            missed: Vec::new(),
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
        let (metrics, _) = decoded.verify(&schedule, 2_000, [9; 32], 7_200).unwrap();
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
        assert!(subset.verify(&schedule, 1_000, [9; 32], 14_400).is_err());
        data.proofs.extend(evidence([2; 32], 3, 500, 2).proofs);
        assert!(close(data.clone()).is_err());
        let mut payload = data.proofs[1].payload();
        payload.verifier_id = account;
        data.proofs[1] = RelayBandwidthProofV1::try_sign(payload, other.private_key()).unwrap();
        close(data)
            .unwrap()
            .verify(&schedule, 1_000, [9; 32], 14_400)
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
        assert!(epoch.verify(&trust, 1_000, [8; 32], 14_400).is_err());
        assert!(epoch.verify(&trust, 1_000, [9; 32], 14_399).is_err());
        trust.network_id =
            NetworkId::from_genesis_hash(iroha_crypto::HashOf::from_untyped_unchecked(
                iroha_crypto::Hash::new(b"different-genesis"),
            ));
        assert!(epoch.verify(&trust, 1_000, [9; 32], 14_400).is_err());
        trust = policy();
        trust.chain_id = "different-chain".into();
        assert!(epoch.verify(&trust, 1_000, [9; 32], 14_400).is_err());
        trust = policy();
        trust.auditor = key(43).public_key().clone();
        assert!(matches!(
            epoch.verify(&trust, 1_000, [9; 32], 14_400),
            Err(EpochError::Signature)
        ));
        trust.auditor = key(41).public_key().clone();
        assert!(trust.validate().is_err());
        trust = policy();
        trust.measurement_verifiers = vec![AccountId::new(key(43).public_key().clone())];
        assert!(matches!(
            epoch.verify(&trust, 1_000, [9; 32], 14_400),
            Err(EpochError::Measurements)
        ));
        epoch.statement.evidence.uptime_seconds -= 1;
        assert!(matches!(
            epoch.verify(&policy(), 1_000, [9; 32], 14_400),
            Err(EpochError::Signature)
        ));
    }

    #[test]
    fn auditor_cannot_finalize_partial_duplicate_tampered_or_misplaced_evidence() {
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
        data.relay_id = [2; 32];
        assert!(close(data).is_err());
        // A valid measurement of the same relay identity on another network.
        let mut data = sample.clone();
        let mut payload = data.proofs[0].payload();
        payload.network_id = NetworkId::from_genesis_hash(
            iroha_crypto::HashOf::from_untyped_unchecked(iroha_crypto::Hash::new(b"other")),
        );
        data.proofs[0] = RelayBandwidthProofV1::try_sign(payload, key(41).private_key()).unwrap();
        assert!(data.proofs[0].verify_signature().is_ok());
        assert!(close(data).is_err());
        let mut data = sample.clone();
        data.epoch = 0;
        assert!(close(data).is_err());
        let mut data = sample;
        data.uptime_seconds = 3_601;
        assert!(close(data).is_err());
    }

    fn missed(seed: u8, count: u32, reason: &str) -> MissedMeasurementsV1 {
        MissedMeasurementsV1 {
            verifier_id: AccountId::new(key(seed).public_key().clone()),
            count,
            reason: reason.into(),
        }
    }

    /// Two verifiers with two measurements each. `bytes` lists `(verifier seed, verified bytes)`.
    fn pair_schedule(bytes: &[(u8, u128)]) -> (RelayEpochPolicyV1, RelayEpochEvidenceV1) {
        let mut schedule = policy();
        schedule
            .measurement_verifiers
            .push(AccountId::new(key(44).public_key().clone()));
        schedule.measurements_per_verifier = 2;
        let mut data = evidence([1; 32], 1, 0, 1);
        let template = data.proofs.remove(0).payload();
        for (index, (seed, verified_bytes)) in bytes.iter().enumerate() {
            let signer = key(*seed);
            let mut payload = template.clone();
            payload.measurement_id = [u8::try_from(index).unwrap() + 1; 32];
            payload.verified_bytes = *verified_bytes;
            payload.verifier_id = AccountId::new(signer.public_key().clone());
            data.proofs
                .push(RelayBandwidthProofV1::try_sign(payload, signer.private_key()).unwrap());
        }
        (schedule, data)
    }

    fn settle(
        schedule: &RelayEpochPolicyV1,
        data: RelayEpochEvidenceV1,
        target: u128,
    ) -> Result<RelayEpochMetricsV1, EpochError> {
        let report = FinalizedRelayEpochV1::finalize(schedule, [9; 32], data, &key(40), 7_200)?;
        Ok(report.verify(schedule, target, [9; 32], 7_200)?.0)
    }

    #[test]
    fn one_verifier_cannot_supply_more_than_its_share_or_block_the_epoch() {
        // A single `u128::MAX` proof used to overflow the sum and make the epoch unpayable.
        let (schedule, data) =
            pair_schedule(&[(41, u128::MAX), (41, u128::MAX), (44, 100), (44, 23)]);
        let metrics = settle(&schedule, data, 1_001).unwrap();
        assert_eq!(metrics.verified_bandwidth_bytes, 501 + 123);
        // Full participation reaches exactly the target, including an uneven remainder.
        let (schedule, data) = pair_schedule(&[(41, 900), (41, 900), (44, 900), (44, 900)]);
        assert_eq!(
            settle(&schedule, data, 1_001)
                .unwrap()
                .verified_bandwidth_bytes,
            1_001
        );
    }

    #[test]
    fn missed_measurements_must_be_signed_and_lower_the_verified_share() {
        let (schedule, partial) = pair_schedule(&[(41, 400), (41, 400), (44, 400)]);
        // An unexplained gap is refused rather than treated as zero.
        assert!(matches!(
            settle(&schedule, partial.clone(), 1_000),
            Err(EpochError::Measurements)
        ));
        let mut stated = partial.clone();
        stated.missed = vec![missed(44, 1, "verifier offline")];
        let metrics = settle(&schedule, stated.clone(), 1_000).unwrap();
        assert_eq!(metrics.measurement_ids.len(), 3);
        assert_eq!(metrics.verified_bandwidth_bytes, 500 + 400);
        // The auditor's signature covers the statement.
        let mut report =
            FinalizedRelayEpochV1::finalize(&schedule, [9; 32], stated, &key(40), 7_200).unwrap();
        report.statement.evidence.missed[0].reason.push('!');
        assert!(matches!(
            report.verify(&schedule, 1_000, [9; 32], 7_200),
            Err(EpochError::Signature)
        ));
        for invalid in [
            vec![missed(44, 2, "too many")],
            vec![missed(44, 0, "none")],
            vec![missed(44, 1, " ")],
            vec![missed(44, 1, &"x".repeat(257))],
            vec![missed(45, 1, "not on the roster")],
            vec![missed(41, 1, "already proven")],
        ] {
            let mut data = partial.clone();
            data.missed = invalid;
            assert!(settle(&schedule, data, 1_000).is_err());
        }
    }

    #[test]
    fn measurement_below_the_confidence_floor_is_refused_and_can_be_listed_as_missed() {
        let (schedule, sample) = pair_schedule(&[(41, 400), (41, 400), (44, 400), (44, 400)]);
        let with_confidence = |value: u16| {
            let mut data = sample.clone();
            let mut payload = data.proofs[3].payload();
            payload.confidence.confidence_per_mille = value;
            data.proofs[3] =
                RelayBandwidthProofV1::try_sign(payload, key(44).private_key()).unwrap();
            data
        };
        let floor = schedule.measurement_confidence_floor_per_mille;
        let metrics = settle(&schedule, with_confidence(floor), 1_000).unwrap();
        assert_eq!(metrics.measurement_ids.len(), 4);
        assert_eq!(metrics.confidence_floor_per_mille, floor);

        let mut weak = with_confidence(floor - 1);
        assert!(matches!(
            settle(&schedule, weak.clone(), 1_000),
            Err(EpochError::MeasurementConfidence)
        ));
        // Naming it as missed next to the proof exceeds the schedule. The proof has to go.
        weak.missed = vec![missed(44, 1, "confidence below the approved floor")];
        assert!(settle(&schedule, weak.clone(), 1_000).is_err());
        weak.proofs.pop();
        let metrics = settle(&schedule, weak, 1_000).unwrap();
        assert_eq!(metrics.measurement_ids.len(), 3);
        assert_eq!(metrics.verified_bandwidth_bytes, 500 + 400);
    }

    #[test]
    fn missed_statement_is_canonical_and_can_cover_the_whole_schedule() {
        let (schedule, mut data) = pair_schedule(&[]);
        data.missed = vec![missed(44, 2, "outage"), missed(41, 2, "outage")];
        let close = |data| {
            FinalizedRelayEpochV1::finalize(&schedule, [9; 32], data, &key(40), 7_200).unwrap()
        };
        let first = close(data.clone());
        data.missed.reverse();
        assert_eq!(
            norito::encode_canonical(&first).unwrap(),
            norito::encode_canonical(&close(data)).unwrap()
        );
        let (metrics, _) = first.verify(&schedule, 1_000, [9; 32], 7_200).unwrap();
        assert_eq!(metrics.confidence_floor_per_mille, 0);
        assert_eq!(metrics.verified_bandwidth_bytes, 0);
        assert!(metrics.measurement_ids.is_empty());
    }
}
