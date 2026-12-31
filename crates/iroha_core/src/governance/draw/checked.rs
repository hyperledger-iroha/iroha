//! Checked governance rankings preserving original account codec refusals.

use super::*;
use norito::core::DecodeAttemptError;
use std::io::Write;

/// Preserve the original Norito observer and charges for each body/account pair.
fn encode_score_input(
    account: &impl norito::codec::Encode,
    writer: &mut impl Write,
) -> Result<(), DecodeAttemptError> {
    norito::core::classify_decode_attempt(|| {
        norito::codec::encode_adaptive_into(account, writer).map(|_| ())
    })
}

fn score(
    prefix: &Blake2b512,
    account: &impl norito::codec::Encode,
) -> Result<[u8; 32], DecodeAttemptError> {
    struct Writer(Blake2b512);
    impl Write for Writer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Writer(prefix.clone());
    encode_score_input(account, &mut writer)?;
    let digest = writer.0.finalize();
    let mut output = [0; 32];
    output.copy_from_slice(&digest[..32]);
    Ok(output)
}

/// Rank a single SCCP draw without materializing either the electorate or a score per
/// citizen. The SCCP seed is already network-, pulse- and sequence-bound. The same
/// checked account scoring and ordering as Parliament apply to this separate domain.
/// The input borrows unique keys in canonical order from the original citizen table.
/// An oversized snapshot has no usable prefix.
pub(crate) fn pause_panel_ranking<'a>(
    seed: &[u8; 32],
    candidates: impl Iterator<Item = &'a AccountId>,
    winners: &mut [Option<&'a AccountId>],
) -> Result<Option<usize>, DecodeAttemptError> {
    use iroha_data_model::governance::types::{
        MAX_PARLIAMENT_CANDIDATE_SNAPSHOT_BYTES_V1, MAX_PARLIAMENT_CITIZENS_V1,
    };
    use norito::core;

    let prefix = Blake2b512::new()
        .chain_update(b"iroha:beacon-sortition:v1:sccp:pause-panel|")
        .chain_update(seed);
    let mut top = [([0_u8; 32], None); 27];
    winners.fill(None);
    if winners.len() > top.len() {
        return Ok(None);
    }
    let mut count = 0;
    let flags = core::default_encode_flags();
    let mut entries_bytes: usize = 0;
    for (index, account) in candidates.enumerate() {
        if index >= MAX_PARLIAMENT_CITIZENS_V1 as usize {
            return Ok(None);
        }
        let size = {
            let _guard = core::DecodeFlagsGuard::enter(flags);
            core::classify_decode_attempt(|| core::encoded_payload_len(account))?
        };
        let prefix_bytes = core::seq_len_prefix_len_with_flags(index + 1, flags);
        let Some(next) = entries_bytes
            .checked_add(core::len_prefix_len_with_flags(size, flags))
            .and_then(|n| n.checked_add(size))
            .filter(|n| {
                *n <= MAX_PARLIAMENT_CANDIDATE_SNAPSHOT_BYTES_V1.saturating_sub(prefix_bytes)
            })
        else {
            return Ok(None);
        };
        entries_bytes = next;
        let rank = score(&prefix, account)?;
        // Ties follow the ascending canonical input order. Never retain more
        // than 3k scores, even at the 65,536-citizen limit.
        let position = top[..count].partition_point(|(previous, _)| previous >= &rank);
        if position < winners.len() {
            count = (count + 1).min(winners.len());
            top.copy_within(position..count - 1, position + 1);
            top[position] = (rank, Some(account));
        }
    }
    for (winner, (_, account)) in winners.iter_mut().zip(top) {
        *winner = account;
    }
    Ok(Some(count))
}

/// The best `limit` of `candidates` under one future pulse, in account order: the people an
/// economic assembly may still invite. Its own domain keeps this rank independent of the
/// rank of the same person for any body.
pub(crate) fn assembly_pool_checked_v1(
    network_id: &NetworkId,
    pulse_height: u64,
    future_beacon: &[u8; 32],
    candidates: &[AccountId],
    limit: usize,
) -> Result<Vec<AccountId>, DecodeAttemptError> {
    let snapshot = candidate_snapshot(candidates);
    let seed = sortition::compute_seed(
        network_id,
        pulse_height,
        future_beacon,
        b"gov:parliament:economic-assembly:v1",
    );
    let prefix = score_prefix(
        b"iroha:beacon-sortition:v1:parliament:economic-assembly|",
        &seed,
    );
    let mut best: Vec<AccountId> =
        ranked_indices(&snapshot, limit, |index| score(&prefix, &snapshot[index]))?
            .into_iter()
            .map(|index| snapshot[index].clone())
            .collect();
    best.sort_unstable();
    Ok(best)
}

/// Derive the bounded body plan of [`bounded_plan_from_rankings`] while retaining original
/// account-encoding refusals of the per-body ranking scores.
pub(crate) fn derive_bounded_body_plan_checked_v1(
    sizing: &dyn ParliamentDrawSizingV1,
    network_id: &NetworkId,
    pulse_height: u64,
    future_beacon: &[u8; 32],
    candidates: &[AccountId],
    bodies: &[ParliamentBody],
    maximum_cap: u32,
) -> Result<Option<ParliamentDrawPlan>, DecodeAttemptError> {
    let candidates = candidate_snapshot(candidates);
    let caps = smallest_feasible_assignment_cap(sizing, candidates.len(), bodies)..=maximum_cap;
    if caps.is_empty() {
        // Even a perfectly balanced draw cannot seat this many invitations. The
        // verdict still depends on every account encoding, in the original order.
        for _ in bodies {
            for index in 0..candidates.len() {
                encode_score_input(&candidates[index], &mut std::io::sink())?;
            }
        }
        return Ok(None);
    }
    let limit = ranking_limit(sizing, candidates.len(), bodies);
    let mut rankings = Vec::with_capacity(bodies.len());
    for body in bodies {
        let seed = sortition::compute_seed(
            network_id,
            pulse_height,
            future_beacon,
            body_seed_domain(*body),
        );
        let prefix = score_prefix(body_input_domain(*body), &seed);
        rankings.push(ranked_indices(&candidates, limit, |index| {
            score(&prefix, &candidates[index])
        })?);
    }
    Ok(bounded_plan_from_rankings(
        sizing,
        &candidates,
        bodies,
        &rankings,
        pulse_height,
        caps,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{Algorithm, Hash, HashOf, KeyPair};

    struct Sizing;
    impl ParliamentDrawSizingV1 for Sizing {
        fn target_seats(&self, _: ParliamentBody) -> usize {
            2
        }
        fn alternates(&self, _: ParliamentBody) -> usize {
            1
        }
    }

    #[test]
    fn checked_draw_preserves_original_scores_and_bounded_assignments() {
        use iroha_data_model::account::{MultisigMember, MultisigPolicy};
        let keys: Vec<_> = (1..=4)
            .map(|seed| {
                KeyPair::from_seed(vec![seed; 32], Algorithm::Ed25519)
                    .public_key()
                    .clone()
            })
            .collect();
        let mut candidates: Vec<_> = keys.iter().cloned().map(AccountId::new).collect();
        let members = keys
            .iter()
            .map(|key| MultisigMember::new(key.clone(), 1).unwrap())
            .collect();
        candidates.push(AccountId::new_multisig(
            MultisigPolicy::new(2, members).unwrap(),
        ));
        let network =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([3; 32])));
        for body in iroha_data_model::governance::types::PARLIAMENT_BODIES_V1 {
            for candidate in &candidates {
                let domain = body_input_domain(body);
                let prefix = score_prefix(domain, &[9; 64]);
                let expected =
                    Blake2b512::digest(sortition::build_input(domain, &[9; 64], candidate));
                assert_eq!(score(&prefix, candidate).unwrap(), expected[..32]);
                assert_eq!(scored_output(&prefix, candidate), expected[..32]);
            }
        }
        let bodies = [ParliamentBody::RulesCommittee, ParliamentBody::PolicyJury];
        for cap in 0..=2 {
            assert_eq!(
                derive_bounded_body_plan_checked_v1(
                    &Sizing,
                    &network,
                    17,
                    &[5; 32],
                    &candidates,
                    &bodies,
                    cap
                )
                .unwrap(),
                derive_bounded_body_plan_v1(
                    &Sizing,
                    &network,
                    17,
                    &[5; 32],
                    &candidates,
                    &bodies,
                    cap
                ),
            );
        }
    }

    #[test]
    fn checked_sortition_score_retains_original_encoder_scratch_refusal() {
        // A heap's canonical encoding is deterministic but sorts through serializer scratch.
        let accounts = std::collections::BinaryHeap::from([(1_u64, 2_u64)]);
        let error = norito::core::with_decode_limits_scope(
            norito::core::DecodeLimits::new(usize::MAX, usize::MAX, usize::MAX, 0, usize::MAX),
            || score(&score_prefix(b"original-input", &[3; 64]), &accounts),
        )
        .unwrap_err();
        assert_eq!(
            error.kind(),
            norito::core::DecodeAttemptErrorKind::EnclosingLimit
        );
        let original = error.local_refusal().unwrap();
        let reducer =
            crate::governance::parliament_anonymous::AnonymousParliamentErrorV1::from(error);
        assert_eq!(reducer.original_codec_refusal(), Some(&original));
    }

    #[test]
    fn an_impossible_cap_keeps_every_account_encoding_and_its_first_refusal() {
        use norito::core::{
            EncodeWorkBudget, EncodeWorkLimits, with_bounded_encode_work,
            with_cumulative_encode_work,
        };

        let account = AccountId::new(
            KeyPair::try_from_seed(vec![11; 32], Algorithm::Ed25519)
                .unwrap()
                .into_parts()
                .0,
        );
        let network =
            NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::prehashed([3; 32])));
        let bodies = [ParliamentBody::RulesCommittee, ParliamentBody::PolicyJury];
        let draw = |cap, operations| {
            let mut budget = EncodeWorkBudget::new(usize::MAX, operations);
            let mut verdict = None;
            let outcome = with_cumulative_encode_work(&mut budget, || {
                with_bounded_encode_work(
                    EncodeWorkLimits {
                        max_frame_bytes: usize::MAX,
                        max_byte_visits: usize::MAX,
                        max_operations: operations,
                        max_depth: 64,
                    },
                    || {
                        verdict = Some(
                            derive_bounded_body_plan_checked_v1(
                                &Sizing,
                                &network,
                                17,
                                &[5; 32],
                                std::slice::from_ref(&account),
                                &bodies,
                                cap,
                            )
                            .map(|plan| plan.is_some())
                            .map_err(|error| error.kind()),
                        );
                        Ok(())
                    },
                )
            })
            .unwrap();
            (
                verdict.unwrap(),
                outcome.is_ok(),
                operations - budget.remaining_operations(),
            )
        };
        let (admitted, completed, operations) = draw(2, usize::MAX);
        assert_eq!((admitted, completed), (Ok(true), true));
        assert!(operations > 0);
        assert_eq!(draw(1, operations), (Ok(false), true, operations));
        let late_refusal = draw(2, operations - 1);
        assert!(late_refusal.0.is_err());
        assert!(!late_refusal.1);
        assert_eq!(draw(1, operations - 1), late_refusal);
    }

    #[test]
    fn checked_candidate_snapshot_bounds_preserve_the_installed_verdict() {
        use crate::governance::parliament::{
            candidate_snapshot_fits_resource_bounds_checked_v1 as checked,
            candidate_snapshot_fits_resource_bounds_v1 as installed,
        };
        let account = AccountId::new(
            KeyPair::from_seed(vec![7; 32], Algorithm::Ed25519)
                .public_key()
                .clone(),
        );
        for candidates in [Vec::new(), vec![account.clone(); 2]] {
            assert_eq!(checked(&candidates).unwrap(), installed(&candidates));
        }
        let excessive =
            vec![
                account;
                iroha_data_model::governance::types::MAX_PARLIAMENT_CITIZENS_V1 as usize + 1
            ];
        assert!(!checked(&excessive).unwrap());
        assert!(!installed(&excessive));
    }
}
