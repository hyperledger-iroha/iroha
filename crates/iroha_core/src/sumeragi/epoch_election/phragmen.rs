//! Sequential Phragmén on approval tranches derived from reconciled XOR lots.
//! Only selection uses stake. The output contains equal-vote seats and their original proofs.

use crypto_bigint::{CheckedAdd, U576, U2048};
use iroha_data_model::account::AccountId;
use iroha_primitives::numeric::XOR_QUANTITY_SCALE;

use super::{
    AllocationBudget, Attempt, BoundaryCaptureError, ChargedBuffer, PublicLaneStakeShare, Quantity,
    RankedSeat, SelectedCommittee, ValidatorElectionPolicyV1,
};

// One unit of load per seat. A quantity fits in 511 magnitude bits before scaling by
// at most 10^9. Even consecutive 576-bit backing values have distinct initial scores.
// With positive integral backing each round increases peak load by at most UNIT.
// Thus all sums of weighted loads fit in 576 + 1152 + 6 bits for up to 31 rounds.
const UNIT: U2048 = U2048::ONE.shl_vartime(1152);

fn minor_units(amount: &Quantity) -> Result<U576, &'static str> {
    let decimals = XOR_QUANTITY_SCALE
        .checked_sub(amount.scale())
        .ok_or("over-precision XOR in election")?;
    let mut bytes = [0; 72];
    let digits = amount.mantissa().magnitude_u32_digits();
    if digits.len() > bytes.len() / 4 {
        return Err("XOR magnitude exceeds election domain");
    }
    for (chunk, digit) in bytes.chunks_exact_mut(4).zip(digits) {
        chunk.copy_from_slice(&digit.to_le_bytes());
    }
    U576::from_le_slice(&bytes)
        .checked_mul(&U576::from_u64(10_u64.pow(decimals)))
        .into_option()
        .ok_or("XOR conversion overflow")
}

fn backing(share: &PublicLaneStakeShare, first: u64) -> Result<U576, &'static str> {
    // Pending withdrawals live outside lots, even when still slashable.
    share
        .lots
        .range(..=first)
        .try_fold(U576::ZERO, |sum, (_, amount)| {
            sum.checked_add(&minor_units(amount)?)
                .into_option()
                .ok_or("XOR lot sum overflow")
        })
}

pub(super) struct Candidate<'a> {
    seat: RankedSeat<'a>,
    support: U576,
    // A winner retains its final score so approving tranches can refer to it by index.
    score: U2048,
    elected: bool,
}

impl<'a> Candidate<'a> {
    pub(super) fn new(
        seat: RankedSeat<'a>,
        own: &PublicLaneStakeShare,
        first: u64,
    ) -> Result<Self, &'static str> {
        Ok(Self {
            seat,
            support: backing(own, first)?,
            score: UNIT,
            elected: false,
        })
    }
}

struct Approval<'a> {
    owner: &'a AccountId,
    candidate: usize,
    amount: U576,
    last_winner: Option<usize>,
}

fn next_seat(
    candidates: &mut [Candidate<'_>],
    edges: &mut [Approval<'_>],
) -> Result<usize, &'static str> {
    for candidate in candidates.iter_mut().filter(|c| !c.elected) {
        candidate.score = UNIT;
    }
    // For amounts a <= b, tranche (0,a] approves both, and (a,b] only the larger.
    // Each edge approves the entire prefix ending there. Equal amounts have zero
    // additional width. This avoids materializing a quadratic approval graph.
    for group in edges.chunk_by(|a, b| a.owner == b.owner) {
        let mut previous = U576::ZERO;
        let mut prefix = U2048::ZERO;
        for edge in group {
            if let Some(index) = edge.last_winner {
                let width = edge.amount - previous;
                prefix += candidates[index]
                    .score
                    .checked_mul(&width)
                    .into_option()
                    .ok_or("weighted nomination load overflow")?;
            }
            previous = edge.amount;
            let candidate = &mut candidates[edge.candidate];
            if !candidate.elected {
                candidate.score += prefix;
            }
        }
    }
    for candidate in candidates.iter_mut().filter(|c| !c.elected) {
        let support = candidate
            .support
            .to_nz_vartime()
            .ok_or("unbacked candidate")?;
        let (quotient, remainder) = candidate.score.div_rem_vartime(&support);
        candidate.score = if remainder == U576::ZERO {
            quotient
        } else {
            quotient + U2048::ONE
        };
    }
    let (winner, candidate) = candidates
        .iter_mut()
        .enumerate()
        .filter(|(_, c)| !c.elected)
        .min_by(|(_, a), (_, b)| {
            (a.score, a.seat.rank, &a.seat.record.peer_id).cmp(&(
                b.score,
                b.seat.rank,
                &b.seat.record.peer_id,
            ))
        })
        .ok_or("committee exceeds eligible pool")?;
    candidate.elected = true;
    for group in edges.chunk_by_mut(|a, b| a.owner == b.owner) {
        if let Some(end) = group.iter().position(|edge| edge.candidate == winner) {
            for edge in &mut group[..=end] {
                edge.last_winner = Some(winner);
            }
        }
    }
    Ok(winner)
}

pub(super) fn elect<'a>(
    candidates: &mut [Candidate<'a>],
    nominations: &[&PublicLaneStakeShare],
    policy: &ValidatorElectionPolicyV1,
    first: u64,
    budget: &AllocationBudget,
) -> Result<SelectedCommittee<'a>, Attempt<BoundaryCaptureError>> {
    let mut selected = SelectedCommittee::empty();
    let cap = candidates.len().min(policy.max_validators as usize);
    if cap < 4 {
        return Ok(selected);
    }
    let seats = 1 + 3 * ((cap - 1) / 3);
    candidates.sort_unstable_by(|a, b| a.seat.record.validator.cmp(&b.seat.record.validator));
    let floor = minor_units(&policy.min_nomination_bond)?;
    let mut edges =
        ChargedBuffer::new(nominations.len(), budget).map_err(BoundaryCaptureError::from)?;
    for share in nominations {
        let Ok(candidate) =
            candidates.binary_search_by(|c| c.seat.record.validator.cmp(&share.validator))
        else {
            continue;
        };
        let amount = backing(share, first)?;
        if amount < floor {
            continue;
        }
        let entry = &mut candidates[candidate];
        entry.support = entry
            .support
            .checked_add(&amount)
            .into_option()
            .ok_or("candidate backing overflow")?;
        edges
            .try_push(Approval {
                owner: &share.staker,
                candidate,
                amount,
                last_winner: None,
            })
            .map_err(|_| "nomination count changed during selection")?;
    }
    let edges = edges.as_mut_slice();
    edges.sort_unstable_by_key(|e| (e.owner, e.amount, e.candidate));
    for round in 0..seats {
        let winner = next_seat(candidates, edges)?;
        selected.seats[round] = Some(candidates[winner].seat);
    }
    selected.count = seats;
    selected.finish();
    Ok(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_minor_units_and_score_resolution_cover_the_quantity_domain() {
        assert_eq!(
            minor_units(&"0.000000001".parse().unwrap()).unwrap(),
            U576::ONE
        );
        assert_eq!(
            minor_units(&"1.25".parse().unwrap()).unwrap(),
            U576::from_u64(1_250_000_000)
        );
        assert!(minor_units(&"0.0000000001".parse().unwrap()).is_err());
        let large: Quantity = "1".repeat(153).parse().unwrap();
        let backing = minor_units(&large).unwrap();
        assert!(backing > U576::ONE.shl_vartime(512));
        let previous = backing - U576::ONE;
        assert!(
            UNIT.div_rem_vartime(&backing.to_nz_vartime().unwrap()).0
                < UNIT.div_rem_vartime(&previous.to_nz_vartime().unwrap()).0
        );
    }
}
