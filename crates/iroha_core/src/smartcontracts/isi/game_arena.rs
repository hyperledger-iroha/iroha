//! Arena deposit accounting and the proof boundary for verified allocations.
//!
//! This module has no authority to mutate World. Native game V1 instructions retain
//! their installed payout semantics. A governed implementation must additionally
//! authenticate the wallet, asset, manifest and ledger state before moving funds.

use super::{game_custody_account_v1, game_dispute_root_v1, validate_statement};
use crate::execution_proofs::{
    GameProofHistoryV1, qualified_arena_profile_v1, verify_game_proof_for_history_v1,
};
use iroha_data_model::{
    arena::{ArenaParticipantV1, ArenaResultV1, ArenaTermsV1, GamePayoutAllocationV1},
    execution_proofs::{ExecutionProofEnvelopeV1, ExecutionPublicInputsV1},
    game::{
        GAME_ADMISSION_MAX_PARTICIPANT_DATA_BYTES_V1, GAME_MAX_PARTICIPANTS_V1,
        GameAdmissionBodyV1, GameOutcomeV1, GamePayoutClaimV1, GamePhaseV1, GameSessionRecordV1,
        game_message_hash_v1,
    },
};
use iroha_primitives::numeric::{MAX_DECIMAL_SCALE, Quantity};

/// Immutable deposit projection in original slot order. Its arithmetic can be
/// checked independently of a gameplay proof, including during recovery.
#[derive(Debug)]
pub struct ArenaPoolV1 {
    minimum: Quantity,
    scale: u32,
    deposits: Vec<Quantity>,
    total: Quantity,
}

impl ArenaPoolV1 {
    /// Reconstruct the original pool from compact terms and the canonical admission.
    ///
    /// # Errors
    /// Rejects invalid admission, terms, deposit payloads, precision or pool overflow.
    pub fn from_admission(
        application_parameters: &[u8],
        admission: &GameAdmissionBodyV1,
        scale: u32,
    ) -> Result<Self, &'static str> {
        let terms = ArenaTermsV1::decode_exact(application_parameters)?;
        if scale > MAX_DECIMAL_SCALE || terms.minimum_deposit.scale() > scale {
            return Err("Arena minimum or precision exceeds the frozen asset scale");
        }
        admission
            .validate()
            .map_err(|_| "invalid Arena admission")?;
        let mut pool = Self {
            minimum: terms.minimum_deposit,
            scale,
            deposits: Vec::with_capacity(admission.participants.len()),
            total: Quantity::zero(),
        };
        for participant in &admission.participants {
            let seat = ArenaParticipantV1::decode_exact(&participant.application_data)?;
            pool.total = pool.total_with(&seat.deposit)?;
            pool.deposits.push(seat.deposit);
        }
        Ok(pool)
    }

    fn total_with(&self, deposit: &Quantity) -> Result<Quantity, &'static str> {
        if self.deposits.len() >= GAME_MAX_PARTICIPANTS_V1
            || deposit < &self.minimum
            || deposit.scale() > self.scale
        {
            return Err("Arena deposit violates roster, minimum or precision limits");
        }
        self.total
            .checked_add(deposit)
            .map_err(|_| "Arena pool overflow")
    }

    /// Check the exact wallet-approved debit against the candidate admission
    /// bytes and return the resulting liability without changing the pool.
    ///
    /// # Errors
    /// Rejects a different debit, an invalid deposit, a full roster or overflow.
    pub fn liability_after_join(
        &self,
        expected_stake: &Quantity,
        application_data: &[u8],
    ) -> Result<Quantity, &'static str> {
        let seat = ArenaParticipantV1::decode_exact(application_data)?;
        if &seat.deposit != expected_stake {
            return Err("Arena deposit differs from the wallet-approved debit");
        }
        self.total_with(&seat.deposit)
    }

    /// Total of all original deposits, including those of removed participants.
    #[must_use]
    pub fn total(&self) -> &Quantity {
        &self.total
    }

    /// Exact refunds for cancellation of an unstartable lobby. Zero claims are omitted.
    #[must_use]
    pub fn refunds(&self) -> Vec<GamePayoutAllocationV1> {
        (0_u8..)
            .zip(&self.deposits)
            .filter(|(_, amount)| !amount.is_zero())
            .map(|(slot, amount)| GamePayoutAllocationV1 {
                slot,
                amount: amount.clone(),
            })
            .collect()
    }

    /// Check candidate allocations without authenticating any gameplay.
    /// The application result determines recipients independently of winner slots.
    ///
    /// # Errors
    /// Rejects noncanonical results, out-of-roster slots, excess precision, overflow
    /// or any award vector that fails to conserve all original deposits.
    pub fn check_result(&self, result: &[u8]) -> Result<ArenaResultV1, &'static str> {
        let candidate = ArenaResultV1::decode_exact(result)?;
        let mut sum = Quantity::zero();
        for award in &candidate.allocations {
            if usize::from(award.slot) >= self.deposits.len() || award.amount.scale() > self.scale {
                return Err("Arena award outside roster or frozen precision");
            }
            sum = sum
                .checked_add(&award.amount)
                .map_err(|_| "Arena allocation overflow")?;
        }
        if sum != self.total {
            return Err("Arena allocations must conserve exact deposits");
        }
        Ok(candidate)
    }

    /// Rebuild closed award entitlements against an authenticated terminal result
    /// or an independently established cancellation (`None`).
    ///
    /// # Errors
    /// Rejects altered awards, increased or imprecise remainders and any difference
    /// between the outstanding sum and retained liability.
    pub fn check_claims(
        &self,
        terminal_result: Option<&[u8]>,
        claims: &[GamePayoutClaimV1],
        liability: &Quantity,
    ) -> Result<(), &'static str> {
        let expected = match terminal_result {
            Some(bytes) => self.check_result(bytes)?.allocations,
            None => self.refunds(),
        };
        if expected.len() != claims.len() {
            return Err("Arena claim count differs from awards");
        }
        let mut outstanding = Quantity::zero();
        for (award, claim) in expected.iter().zip(claims) {
            if claim.slot != award.slot
                || claim.amount != award.amount
                || claim.remaining.scale() > self.scale
            {
                return Err("Arena claim differs from its immutable entitlement");
            }
            // Payouts only reduce what remains of an award.
            if claim.remaining > award.amount {
                return Err("Arena claim differs from its immutable entitlement");
            }
            outstanding = outstanding
                .checked_add(&claim.remaining)
                .map_err(|_| "Arena outstanding claim sum overflow")?;
        }
        if &outstanding != liability {
            return Err("Arena liability differs from outstanding claims");
        }
        Ok(())
    }
}

// Bind raw application payloads to the exact retained statement before the
// compiled relation verifies gameplay. This projection conveys no approval.
fn bound_candidate(
    session: &GameSessionRecordV1,
    proof: &ExecutionProofEnvelopeV1,
    outcome: &GameOutcomeV1,
) -> Result<ArenaResultV1, &'static str> {
    let manifest = &session.manifest;
    if session.version != 1
        || manifest.version != 1
        || session.profile_id != manifest.profile_id
        || !matches!(
            session.phase,
            GamePhaseV1::AwaitingProof | GamePhaseV1::ForcedCommit | GamePhaseV1::ForcedReveal
        )
        // Standalone receipts may predate settlement, but the session only
        // records the receipt id when settlement writes its terminal result.
        || session.verification_id.is_some()
        || session.result.is_some()
        || session.terminal_at_height.is_some()
        || !session.payout_claims.is_empty()
    {
        return Err("inconsistent Arena settlement context");
    }
    // Roster limits apply to all original slots, including removed players.
    let min = usize::from(manifest.min_participants);
    let max = usize::from(manifest.max_participants);
    let seat_limit = usize::from(manifest.max_participant_data_bytes);
    if min == 0
        || max > GAME_MAX_PARTICIPANTS_V1
        || !(min..=max).contains(&session.participants.len())
        || seat_limit > GAME_ADMISSION_MAX_PARTICIPANT_DATA_BYTES_V1
        || session.participants.iter().any(|participant| {
            participant.account == session.custody
                || participant.application_data.len() > seat_limit
        })
    {
        return Err("Arena roster violates the retained admission rules");
    }
    if session.custody
        != game_custody_account_v1(
            &session.network_id,
            &session.session_id,
            &session.asset_definition,
        )
        || session.manifest_hash
            != game_message_hash_v1(&session.network_id, "session-manifest", manifest)
        || session.dispute_root != game_dispute_root_v1(session)
    {
        return Err("inconsistent Arena custody or session commitments");
    }
    validate_statement(session, proof, outcome).map_err(|_| "invalid Arena proof statement")?;
    let pool = ArenaPoolV1::from_admission(
        &manifest.application_parameters,
        &GameAdmissionBodyV1::from_session(session),
        session.payout_scale,
    )?;
    // The proposed minimum must match the opened terms. This check does not
    // authorize variable debits under either installed fixed-stake policy.
    if pool.minimum != session.stake {
        return Err("Arena minimum differs from the retained opening amount");
    }
    if pool.total() != &session.liability {
        return Err("Arena liability differs from original deposits");
    }
    pool.check_result(&outcome.result)
}

/// A verified allocation bound to one exact session statement. Only the
/// qualified compiled relation can produce this value. It cannot be deserialized.
pub struct VerifiedArenaAwardsV1 {
    statement: ExecutionPublicInputsV1,
    allocations: Vec<GamePayoutAllocationV1>,
}

impl VerifiedArenaAwardsV1 {
    /// Verify exact retained history, profile, deposits and result before exposing
    /// awards. No adapter in the installed catalog supports Arena allocations.
    ///
    /// # Errors
    /// Rejects unqualified or incompatible profiles, mismatched statements and
    /// custody, unsealed histories, invalid awards and invalid execution proofs.
    pub fn verify(
        session: &GameSessionRecordV1,
        proof: &ExecutionProofEnvelopeV1,
        outcome: &GameOutcomeV1,
    ) -> Result<Self, &'static str> {
        if !qualified_arena_profile_v1(&session.profile_id) {
            return Err("no qualified Arena allocation relation for this profile");
        }
        let candidate = bound_candidate(session, proof, outcome)?;
        verify_game_proof_for_history_v1(
            proof,
            &session.manifest,
            outcome,
            GameProofHistoryV1 {
                checkpoint: session.checkpoint.as_ref().map(|c| &c.checkpoint),
                anchors: &session.transcript_anchors,
                batches: &session.forced_batches,
                participants: &session.participants,
                epoch: session.epoch,
            },
        )
        .map_err(|_| "Arena execution proof rejected")?;
        Ok(Self {
            statement: proof.statement,
            allocations: candidate.allocations,
        })
    }

    /// Authenticated session statement and its exact awards, consumed together.
    #[must_use]
    pub fn into_parts(self) -> (ExecutionPublicInputsV1, Vec<GamePayoutAllocationV1>) {
        (self.statement, self.allocations)
    }
}

#[cfg(test)]
#[path = "game_arena_tests.rs"]
mod tests;
