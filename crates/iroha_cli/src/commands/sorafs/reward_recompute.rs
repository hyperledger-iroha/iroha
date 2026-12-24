//! Second implementation of the relay reward rules, used to check the payout engine.
//!
//! It reads the signed evidence and the approved budget directly and works in `u128` nano-XOR.
//! It must never call `soranet_incentives` or the engine's metrics code: a shared helper would
//! repeat the same mistake on both sides.
use super::*;
use eyre::ensure;
use sorafs_orchestrator::incentives::RelayEpochEvidenceV1;

/// Independent score and payout for one relay epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Recomputed {
    pub(super) score_per_mille: u64,
    pub(super) payout_nanos: u128,
}

fn overflow() -> eyre::Report {
    eyre!("independent reward calculation left the u128 range")
}

/// Exact nano-XOR value of an amount.
pub(super) fn exact_nanos(amount: &Quantity) -> Result<u128> {
    let mantissa = amount
        .as_numeric()
        .try_mantissa_u128()
        .ok_or_else(overflow)?;
    let scale = amount.scale();
    if let Some(missing) = 9_u32.checked_sub(scale) {
        return 10_u128
            .checked_pow(missing)
            .and_then(|factor| mantissa.checked_mul(factor))
            .ok_or_else(overflow);
    }
    let factor = 10_u128.checked_pow(scale - 9).ok_or_else(overflow)?;
    ensure!(
        mantissa % factor == 0,
        "amount {amount} is finer than one nano-XOR"
    );
    Ok(mantissa / factor)
}

/// Bytes that count towards the target. Each verifier fills at most its own equal share.
fn credited_bytes(budget: &RewardConfig, evidence: &RelayEpochEvidenceV1) -> u128 {
    let target = budget.bandwidth_target_bytes;
    let roster = &budget.epoch_policy.measurement_verifiers;
    let mut unfilled = target;
    let mut verifiers_left = roster.len() as u128;
    let mut credited = 0_u128;
    for verifier in roster {
        // Rounding up while the rest shrinks gives the remainder to the first verifiers.
        let share = unfilled.div_ceil(verifiers_left);
        unfilled -= share;
        verifiers_left -= 1;
        let mut left = share;
        for proof in &evidence.proofs {
            if &proof.verifier_id == verifier {
                left = left.saturating_sub(proof.verified_bytes);
            }
        }
        credited += share - left;
    }
    credited
}

/// Recalculate one epoch from its evidence. The caller has already verified the signatures and
/// the measurement schedule.
pub(super) fn recompute(
    budget: &RewardConfig,
    evidence: &RelayEpochEvidenceV1,
) -> Result<Recomputed> {
    let policy = &budget.epoch_policy;
    let route = budget
        .payout_routes
        .iter()
        .find(|route| {
            route.bond.relay_id == evidence.relay_id
                && (route.first_epoch..=route.last_epoch).contains(&evidence.epoch)
        })
        .ok_or_else(|| eyre!("no approved route covers the relay epoch"))?;

    ensure!(
        evidence.proofs.iter().all(|proof| {
            proof.confidence.confidence_per_mille >= policy.measurement_confidence_floor_per_mille
        }),
        "a measurement is below the approved confidence floor"
    );

    let uptime = u128::from(evidence.uptime_seconds) * 1_000 / u128::from(policy.epoch_secs);
    let bandwidth = credited_bytes(budget, evidence)
        .checked_mul(1_000)
        .ok_or_else(overflow)?
        / budget.bandwidth_target_bytes;
    let uptime_weight = u128::from(budget.uptime_weight_per_mille);
    let weights = uptime_weight + u128::from(budget.bandwidth_weight_per_mille);
    let uptime_share = uptime_weight * 10_000 / weights;
    let score = (uptime * uptime_share + bandwidth * (10_000 - uptime_share)) / 10_000;

    let suspended = evidence.compliance == RelayComplianceStatusV1::Suspended;
    let underbonded =
        route.bond.exit_capable && route.bond.bonded_amount < budget.policy.minimum_exit_bond;
    let scheduled =
        policy.measurement_verifiers.len() as u128 * u128::from(policy.measurements_per_verifier);
    let verified_share = evidence.proofs.len() as u128 * 1_000 / scheduled;
    let payable = !suspended
        && !underbonded
        && uptime >= u128::from(budget.policy.uptime_floor_per_mille)
        && verified_share >= u128::from(policy.verified_share_floor_per_mille);
    let withheld = if evidence.compliance == RelayComplianceStatusV1::Warning {
        u128::from(budget.compliance_penalty_basis_points)
    } else {
        0
    };
    let payout_nanos = if payable {
        // 1,000 per mille times 10,000 basis points.
        exact_nanos(&budget.base_reward)?
            .checked_mul(score * (10_000 - withheld))
            .ok_or_else(overflow)?
            / 10_000_000
    } else {
        0
    };
    Ok(Recomputed {
        // A suspended relay is recorded with a zero score.
        score_per_mille: if suspended && !underbonded {
            0
        } else {
            u64::try_from(score)?
        },
        payout_nanos,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::sorafs::tests::{sample_account_key, sample_reward_config};
    use iroha_crypto::KeyPair;
    use iroha_data_model::soranet::incentives::{
        BandwidthConfidenceV1, RelayBandwidthProofPayloadV1, RelayBandwidthProofV1,
    };
    use rand::{RngExt as _, SeedableRng as _, rngs::StdRng};
    use sorafs_orchestrator::incentives::MissedMeasurementsV1;

    const NOW: u64 = 1_000_000;

    fn verifiers(count: usize) -> Vec<KeyPair> {
        (0..count)
            .map(|index| sample_account_key(&format!("verifier-{index}")))
            .collect()
    }

    /// Evidence for relay `0xab` in epoch 7. Each entry of `bytes` holds one verifier's proofs.
    fn evidence(
        keys: &[KeyPair],
        scheduled: usize,
        uptime_seconds: u64,
        compliance: RelayComplianceStatusV1,
        bytes: &[Vec<u128>],
    ) -> RelayEpochEvidenceV1 {
        let mut proofs = Vec::new();
        let mut missed = Vec::new();
        for (key, bytes) in keys.iter().zip(bytes) {
            let verifier_id = AccountId::new(key.public_key().clone());
            for verified_bytes in bytes {
                let payload = RelayBandwidthProofPayloadV1 {
                    network_id: sample_reward_config().epoch_policy.network_id,
                    relay_id: [0xAB; 32],
                    measurement_id: [u8::try_from(proofs.len() + 1).unwrap(); 32],
                    epoch: 7,
                    verified_bytes: *verified_bytes,
                    verifier_id: verifier_id.clone(),
                    issued_at_unix: 7 * 3_600,
                    confidence: BandwidthConfidenceV1 {
                        sample_count: 1,
                        jitter_p95_ms: 0,
                        confidence_per_mille: 900,
                    },
                    metadata: Metadata::default(),
                };
                proofs.push(RelayBandwidthProofV1::try_sign(payload, key.private_key()).unwrap());
            }
            if bytes.len() < scheduled {
                missed.push(MissedMeasurementsV1 {
                    verifier_id,
                    count: u32::try_from(scheduled - bytes.len()).unwrap(),
                    reason: "client offline".into(),
                });
            }
        }
        RelayEpochEvidenceV1 {
            relay_id: [0xAB; 32],
            epoch: 7,
            uptime_seconds,
            compliance,
            proofs,
            missed,
        }
    }

    fn approve(mut budget: RewardConfig) -> RewardConfig {
        budget.budget_approval_id = Some(budget.budget_digest().unwrap());
        budget
    }

    #[test]
    fn incentives_recompute_follows_the_documented_rules() {
        let keys = verifiers(2);
        let mut budget = sample_reward_config();
        budget.epoch_policy.measurement_verifiers = keys
            .iter()
            .map(|key| AccountId::new(key.public_key().clone()))
            .collect();
        budget.epoch_policy.measurements_per_verifier = 2;
        budget.compliance_penalty_basis_points = 2_500;
        let budget = approve(budget);
        let clean = RelayComplianceStatusV1::Clean;
        let full = || vec![vec![250, 250], vec![250, 250]];
        for (uptime, compliance, bytes, score, payout) in [
            (3_600, clean, full(), 1_000, 100_000_000_000),
            // 95% uptime scores half of 950.
            (3_420, clean, full(), 975, 97_500_000_000),
            // One verifier cannot fill the other's half of the 1,000 byte target.
            (
                3_600,
                clean,
                vec![vec![9_000, 1], vec![0, 0]],
                750,
                75_000_000_000,
            ),
            (
                3_600,
                RelayComplianceStatusV1::Warning,
                full(),
                1_000,
                75_000_000_000,
            ),
            (3_600, RelayComplianceStatusV1::Suspended, full(), 0, 0),
            // 899 per mille uptime is below the floor of 900.
            (3_239, clean, full(), 949, 0),
            // Two of four measurements reach the verified share floor of 500. One does not.
            (
                3_600,
                clean,
                vec![vec![500, 0], vec![]],
                750,
                75_000_000_000,
            ),
            (3_600, clean, vec![vec![500], vec![]], 750, 0),
        ] {
            let evidence = evidence(&keys, 2, uptime, compliance, &bytes);
            assert_eq!(
                recompute(&budget, &evidence).unwrap(),
                Recomputed {
                    score_per_mille: score,
                    payout_nanos: payout,
                }
            );
        }
        let mut other = evidence(&keys, 2, 3_600, clean, &full());
        other.epoch = 11;
        assert!(recompute(&budget, &other).is_err());
        let mut weak = evidence(&keys, 2, 3_600, clean, &full());
        weak.proofs[0].confidence.confidence_per_mille = 899;
        assert!(recompute(&budget, &weak).is_err());
    }

    #[test]
    fn incentives_recompute_agrees_with_the_payout_engine() {
        let mut rng = StdRng::seed_from_u64(0x5EED);
        let mut paid = 0;
        for _ in 0..200 {
            let keys = verifiers(rng.random_range(1..=3));
            let scheduled = rng.random_range(1..=3_usize);
            let mut budget = sample_reward_config();
            budget.epoch_policy.measurement_verifiers = keys
                .iter()
                .map(|key| AccountId::new(key.public_key().clone()))
                .collect();
            budget.epoch_policy.auditor = sample_account_key("auditor").public_key().clone();
            budget.epoch_policy.measurements_per_verifier = u32::try_from(scheduled).unwrap();
            budget.epoch_policy.verified_share_floor_per_mille = rng.random_range(1..=1_000);
            budget.policy.uptime_floor_per_mille = rng.random_range(0..=1_000);
            budget.uptime_weight_per_mille = rng.random_range(0..=500);
            budget.bandwidth_weight_per_mille = rng.random_range(1..=500);
            budget.compliance_penalty_basis_points = rng.random_range(0..=10_000);
            budget.bandwidth_target_bytes = rng.random_range(3..=100_000_u128);
            budget.base_reward = [
                "0.000000007",
                "1.5",
                "100",
                "18446744073709551616.123456789",
            ][rng.random_range(0..4_usize)]
            .parse()
            .unwrap();
            let route = &mut budget.payout_routes[2];
            route.bond.exit_capable = rng.random_bool(0.8);
            if rng.random_bool(0.1) {
                route.bond.bonded_amount = 999_u32.into();
            }
            let route = route.clone();
            let budget = approve(budget);
            let compliance = [
                RelayComplianceStatusV1::Clean,
                RelayComplianceStatusV1::Clean,
                RelayComplianceStatusV1::Warning,
                RelayComplianceStatusV1::Suspended,
            ][rng.random_range(0..4_usize)];
            let target = budget.bandwidth_target_bytes;
            let bytes: Vec<Vec<u128>> = keys
                .iter()
                .map(|_| {
                    let verified = rng.random_range(0..=scheduled);
                    (0..verified)
                        .map(|_| match rng.random_range(0..10_u8) {
                            0 => u128::MAX,
                            _ => rng.random_range(0..=target),
                        })
                        .collect()
                })
                .collect();
            let evidence = evidence(
                &keys,
                scheduled,
                rng.random_range(3_000..=3_600),
                compliance,
                &bytes,
            );
            let approval = budget.budget_approval_id.unwrap();
            let report = FinalizedRelayEpochV1::finalize(
                &budget.epoch_policy,
                approval,
                evidence.clone(),
                &sample_account_key("auditor"),
                NOW,
            )
            .unwrap();
            let engine = RelayRewardEngine::new(budget, approval).unwrap();
            let (reward, _) = engine
                .compute_reward(&report, &route.bond, route.beneficiary.clone(), NOW)
                .unwrap();
            let expected = Recomputed {
                score_per_mille: reward.reward_score,
                payout_nanos: exact_nanos(&reward.payout_amount).unwrap(),
            };
            paid += u32::from(expected.payout_nanos > 0);
            assert_eq!(recompute(engine.config(), &evidence).unwrap(), expected);
        }
        assert!((20..=180).contains(&paid), "one-sided sample: {paid} paid");
    }

    #[test]
    fn incentives_exact_nanos_never_rounds() {
        for (amount, nanos) in [
            ("0", 0),
            ("1.5", 1_500_000_000),
            ("0.000000001", 1),
            ("2.0000000010", 2_000_000_001),
        ] {
            assert_eq!(exact_nanos(&amount.parse().unwrap()).unwrap(), nanos);
        }
        for amount in ["0.0000000001", "340282366920938463463374607431768211455"] {
            assert!(exact_nanos(&amount.parse().unwrap()).is_err());
        }
    }
}
