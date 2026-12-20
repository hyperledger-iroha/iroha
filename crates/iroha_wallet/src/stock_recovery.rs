//! Independent read-side checks for Stock disputes. An approved operation must
//! also execute successfully and reproduce the exact authenticated next row.
use super::*;
use iroha_data_model::{
    game::{
        GAME_CHECKPOINT_WINDOW_BLOCKS_V1, GAME_INPUT_WINDOW_BLOCKS_V1, GameAccessV1,
        GameAdmissionBodyV1, GameForcedBatchV1, GamePayoutClaimV1, GameTranscriptAnchorV1,
        game_dispute_root_v1, game_input_commitment_v1, game_input_message_hash_v1,
        game_message_hash_v1, game_roster_hash_v1,
    },
    isi::game::{
        AdvanceGameDeadlineV1, ChallengeGameSessionV1, CommitGameInputsV1, ExpireGameSessionV1,
        RevealGameInputsV1,
    },
};

/// A single native operation that never admits a participant or changes a stake.
#[derive(Clone)]
pub enum StockRecoveryV1 {
    /// Open the checkpoint selection window with an original gameplay signature.
    Challenge(ChallengeGameSessionV1),
    /// Publish a salted commitment signed by an active participant.
    Commit(CommitGameInputsV1),
    /// Open the exact previously retained commitment.
    Reveal(RevealGameInputsV1),
    /// Advance an expired selection, commitment or reveal window.
    Advance(AdvanceGameDeadlineV1),
    /// Refund an expired lobby with fewer than two entrants.
    Expire(ExpireGameSessionV1),
}

fn verify_player(
    row: &GameSessionRecordV1,
    slot: u8,
    signature: &Signature,
    digest: Hash,
) -> Result<()> {
    let player = row
        .participants
        .get(usize::from(slot))
        .ok_or_else(|| eyre!("unknown Stock player"))?;
    ensure!(
        player.dnf_at_tick.is_none()
            && player.input_key.try_algorithm() == Ok(Algorithm::MlDsa)
            && signature.payload().len() == Algorithm::MlDsa.signature_payload_len()
            && signature.verify(&player.input_key, digest.as_ref()).is_ok(),
        "invalid Stock recovery signature"
    );
    Ok(())
}

pub(super) fn validate_dispute(row: &GameSessionRecordV1) -> Result<()> {
    ensure!(
        row.profile_id == stock_replay_profile_id_v1()
            && row.manifest.application_id == stock_application_id_v1()
            && matches!(row.manifest.access, GameAccessV1::Public)
            && row.manifest.payout_policy == GamePayoutPolicyV1::EqualWinnersOrRefund
            && !row.stake.is_zero()
            && row.payout_scale <= 28
            && row.deadline_height != 0
            && row.pending_certificate.is_none(),
        "unsupported Stock recovery record"
    );
    execution_proofs::validate_retained_stock_history_v1(row)
        .map_err(|_| eyre!("invalid Stock recovery history"))
}

/// Reconstruct the only eligible predecessor and the exact original refund.
///
/// # Errors
/// Rejects an early cancellation, changed roster, surplus liability or unearned claim.
pub fn validate_stock_refund_v1(row: &GameSessionRecordV1) -> Result<()> {
    let count = row.participants.len();
    ensure!(
        row.phase == GamePhaseV1::Cancelled
            && count < 2
            && row
                .terminal_at_height
                .is_some_and(|height| height > row.deadline_height)
            && row.roster_hash
                == game_roster_hash_v1(
                    &row.network_id,
                    &row.session_id,
                    &GameAdmissionBodyV1::from_session(row)
                )
            && row.dispute_root == game_dispute_root_v1(row)
            && row.payout_claims.len() == count
            && row.revision >= 2 + count as u64,
        "invalid Stock refund history"
    );
    let mut original = row.clone();
    original.phase = GamePhaseV1::Lobby;
    original.terminal_at_height = None;
    original.revision = 1 + count as u64;
    original.roster_hash = Hash::new([]);
    original.payout_claims.clear();
    if let Some(claim) = row.payout_claims.first() {
        ensure!(
            claim.slot == 0
                && claim.amount == row.stake
                && claim.remaining <= row.stake
                && claim.remaining == row.liability,
            "invalid Stock refund liability"
        );
        original.liability.clone_from(&row.stake);
    }
    original.dispute_root = game_dispute_root_v1(&original);
    validate_stock_lobby_v1(&original)
}

fn finish_batch(row: &mut GameSessionRecordV1, height: u64) -> Result<()> {
    let mut dnf_slots = Vec::new();
    for (slot, player) in row.participants.iter_mut().enumerate() {
        if player.dnf_at_tick.is_none() && row.input_reveals[slot].is_none() {
            player.dnf_at_tick = Some(row.next_tick);
            dnf_slots.push(slot as u8);
        }
    }
    if !dnf_slots.is_empty() {
        let cp = &row
            .checkpoint
            .as_ref()
            .ok_or_else(|| eyre!("missing Stock checkpoint"))?
            .checkpoint;
        let anchor = GameTranscriptAnchorV1 {
            tick: cp.tick,
            transcript_root: cp.transcript_root,
        };
        if row.transcript_anchors.last() != Some(&anchor) {
            row.transcript_anchors.push(anchor);
        }
    }
    row.forced_batches.push(GameForcedBatchV1 {
        epoch: row.epoch,
        start_tick: row.next_tick,
        dnf_slots,
        inputs: row
            .input_reveals
            .iter_mut()
            .map(|input| input.take().unwrap_or_default())
            .collect(),
    });
    row.input_commitments.fill(None);
    row.next_tick += u32::from(row.manifest.batch_ticks);
    row.epoch += 1;
    row.phase = if row.next_tick >= row.manifest.max_ticks
        || row
            .participants
            .iter()
            .filter(|p| p.dnf_at_tick.is_none())
            .count()
            < usize::from(row.manifest.min_participants)
    {
        GamePhaseV1::AwaitingProof
    } else {
        GamePhaseV1::ForcedCommit
    };
    row.deadline_height = height
        .checked_add(GAME_INPUT_WINDOW_BLOCKS_V1)
        .ok_or_else(|| eyre!("Stock deadline overflow"))?;
    Ok(())
}

impl StockRecoveryV1 {
    /// Independently validate one proposed operation against an authenticated
    /// source at the earliest possible execution height. The observed receipt
    /// must be checked again using its actual block height.
    ///
    /// # Errors
    /// Rejects invalid or stale signatures, phases, openings and deadlines.
    pub fn validate(&self, source: &GameSessionRecordV1, tip: u64) -> Result<()> {
        self.successor(
            source,
            tip.checked_add(1)
                .ok_or_else(|| eyre!("Stock height overflow"))?,
            false,
        )
        .map(|_| ())
    }

    fn successor(
        &self,
        old: &GameSessionRecordV1,
        height: u64,
        paid: bool,
    ) -> Result<GameSessionRecordV1> {
        use GamePhaseV1::*;
        if old.phase == Lobby {
            validate_stock_lobby_v1(old)?;
        } else {
            validate_dispute(old)?;
            ensure!(
                execution_proofs::derive_stock_settlement_v1(old).is_err(),
                "settle the terminal Stock race"
            );
        }
        let mut row = old.clone();
        let expired = height > old.deadline_height;
        let deadline = |window| {
            height
                .checked_add(window)
                .ok_or_else(|| eyre!("Stock deadline overflow"))
        };
        match self {
            Self::Expire(body) => {
                ensure!(
                    body.session_id == old.session_id
                        && old.phase == Lobby
                        && expired
                        && old.participants.len() < 2,
                    "Stock lobby is still startable or open"
                );
                row.phase = Cancelled;
                row.terminal_at_height = Some(height);
                row.roster_hash = game_roster_hash_v1(
                    &old.network_id,
                    &old.session_id,
                    &GameAdmissionBodyV1::from_session(old),
                );
                if !old.participants.is_empty() {
                    if paid {
                        row.liability = Quantity::zero();
                    }
                    row.payout_claims.push(GamePayoutClaimV1 {
                        slot: 0,
                        amount: old.stake.clone(),
                        remaining: row.liability.clone(),
                    });
                }
            }
            Self::Challenge(body) => {
                ensure!(
                    body.session_id == old.session_id
                        && old.phase == Playing
                        && body.epoch == old.epoch,
                    "unexpected Stock challenge"
                );
                verify_player(
                    old,
                    body.slot,
                    &body.signature,
                    game_message_hash_v1(
                        &old.network_id,
                        "challenge",
                        &(old.session_id, old.epoch, body.slot),
                    ),
                )?;
                row.phase = SelectingCheckpoint;
                row.deadline_height = deadline(GAME_CHECKPOINT_WINDOW_BLOCKS_V1)?;
            }
            Self::Advance(body) => {
                ensure!(
                    body.session_id == old.session_id && expired,
                    "Stock deadline has not passed"
                );
                match old.phase {
                    Playing => {
                        row.phase = SelectingCheckpoint;
                        row.deadline_height = deadline(GAME_CHECKPOINT_WINDOW_BLOCKS_V1)?;
                    }
                    SelectingCheckpoint
                        if old
                            .checkpoint
                            .as_ref()
                            .is_some_and(|cp| cp.checkpoint.terminal) =>
                    {
                        row.phase = AwaitingProof;
                    }
                    SelectingCheckpoint | ForcedCommit => {
                        row.phase = if old.phase == SelectingCheckpoint {
                            ForcedCommit
                        } else {
                            ForcedReveal
                        };
                        row.deadline_height = deadline(GAME_INPUT_WINDOW_BLOCKS_V1)?;
                    }
                    ForcedReveal => finish_batch(&mut row, height)?,
                    _ => return Err(eyre!("Stock deadline cannot advance")),
                }
            }
            Self::Commit(body) => {
                let input = &body.input;
                let slot = usize::from(input.slot);
                ensure!(
                    input.session_id == old.session_id
                        && !expired
                        && old.phase == ForcedCommit
                        && input.epoch == old.epoch
                        && input.start_tick == old.next_tick
                        && old.input_commitments.get(slot) == Some(&None),
                    "unexpected Stock commitment"
                );
                verify_player(
                    old,
                    input.slot,
                    &input.signature,
                    game_input_message_hash_v1(&old.network_id, input),
                )?;
                row.input_commitments[slot] = Some(input.commitment);
                if row
                    .participants
                    .iter()
                    .zip(&row.input_commitments)
                    .all(|(p, c)| p.dnf_at_tick.is_some() || c.is_some())
                {
                    row.phase = ForcedReveal;
                    row.deadline_height = deadline(GAME_INPUT_WINDOW_BLOCKS_V1)?;
                }
            }
            Self::Reveal(body) => {
                let input = &body.reveal;
                let slot = usize::from(input.slot);
                ensure!(
                    input.session_id == old.session_id
                        && !expired
                        && old.phase == ForcedReveal
                        && input.epoch == old.epoch
                        && input.start_tick == old.next_tick
                        && old.input_reveals.get(slot) == Some(&None)
                        && old.participants[slot].dnf_at_tick.is_none()
                        && old.input_commitments[slot]
                            == Some(game_input_commitment_v1(&old.network_id, input))
                        && input.payload.len() == 12
                        && input
                            .payload
                            .chunks_exact(2)
                            .all(|pair| pair[0] < 64 && pair[1] == 0),
                    "invalid Stock opening"
                );
                row.input_reveals[slot] = Some(input.payload.clone());
                if row
                    .participants
                    .iter()
                    .zip(&row.input_reveals)
                    .all(|(p, r)| p.dnf_at_tick.is_some() || r.is_some())
                {
                    finish_batch(&mut row, height)?;
                }
            }
        }
        row.revision = row
            .revision
            .checked_add(1)
            .ok_or_else(|| eyre!("Stock revision overflow"))?;
        row.dispute_root = game_dispute_root_v1(&row);
        if row.phase == Cancelled {
            validate_stock_refund_v1(&row)?;
        } else {
            validate_dispute(&row)?;
        }
        Ok(row)
    }
}

impl VerifiedStockReadV1<'_> {
    pub(super) fn verify_recovery(
        &self,
        before: &VerifiedStockReadV1<'_>,
        expected: HashOf<TransactionEntrypoint>,
        committed: &CommittedTransaction,
    ) -> Result<bool> {
        let TransactionEntrypoint::External(tx) = committed.entrypoint() else {
            return Ok(false);
        };
        let Executable::Instructions(list) = tx.instructions() else {
            return Ok(false);
        };
        let Some(first) = list.first() else {
            return Ok(false);
        };
        macro_rules! select {
            ($($ty:ty => $variant:ident),+) => {
                $(if first.as_any().is::<$ty>() {
                    StockRecoveryV1::$variant(self.approved_instruction::<$ty>(expected, committed)?.clone())
                } else)+ { return Ok(false) }
            }
        }
        let op = select!(ChallengeGameSessionV1 => Challenge, CommitGameInputsV1 => Commit,
            RevealGameInputsV1 => Reveal, AdvanceGameDeadlineV1 => Advance, ExpireGameSessionV1 => Expire);
        let successor = op.successor(
            before.session,
            self.block.height(),
            self.session.liability.is_zero(),
        )?;
        ensure!(
            before.block.height() < self.block.height() && &successor == self.session,
            "Stock recovery receipt differs from approved transition"
        );
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{forced_source, key};
    use super::*;
    use iroha_data_model::{
        game::{GameInputCommitmentV1, GameInputRevealV1},
        sumeragi_finality::test_fixtures::NativeFinalityFixture,
    };

    fn started() -> GameSessionRecordV1 {
        let mut row = forced_source(
            NativeFinalityFixture::start_pq("stock-dispute").network_id(),
            &[1],
        );
        row.phase = GamePhaseV1::Playing;
        row.next_tick = 0;
        row.epoch = 0;
        row.revision = 4;
        row.forced_batches.clear();
        row.transcript_anchors.clear();
        row.participants[1].dnf_at_tick = None;
        row.dispute_root = game_dispute_root_v1(&row);
        validate_stock_lobby_v1(&row).unwrap();
        row
    }

    #[test]
    fn challenge_commit_reveal_and_forced_dnf() {
        let mut row = started();
        let session_id = row.session_id;
        let sign = |digest: Hash| Signature::new(key(16).private_key(), digest.as_ref());
        let challenge = StockRecoveryV1::Challenge(ChallengeGameSessionV1 {
            session_id,
            epoch: 0,
            slot: 0,
            signature: sign(game_message_hash_v1(
                &row.network_id,
                "challenge",
                &(session_id, 0_u64, 0_u8),
            )),
        });
        challenge.validate(&row, 1).unwrap();
        row = challenge.successor(&row, 2, false).unwrap();
        assert!(challenge.validate(&row, 2).is_err());
        let advance = StockRecoveryV1::Advance(AdvanceGameDeadlineV1 { session_id });
        assert!(advance.validate(&row, row.deadline_height - 1).is_err());
        row = advance
            .successor(&row, row.deadline_height + 1, false)
            .unwrap();
        let mut reveal = GameInputRevealV1 {
            session_id,
            slot: 0,
            epoch: 0,
            start_tick: 0,
            payload: [1, 0].repeat(6),
            salt: Hash::new(b"salt"),
        };
        let mut input = GameInputCommitmentV1 {
            session_id,
            slot: 0,
            epoch: 0,
            start_tick: 0,
            commitment: game_input_commitment_v1(&row.network_id, &reveal),
            signature: Signature::from_bytes(&[]),
        };
        assert!(
            StockRecoveryV1::Commit(CommitGameInputsV1::new(input.clone()))
                .validate(&row, 33)
                .is_err()
        );
        input.signature = sign(game_input_message_hash_v1(&row.network_id, &input));
        let commit = StockRecoveryV1::Commit(CommitGameInputsV1::new(input));
        row = commit.successor(&row, 34, false).unwrap();
        assert!(commit.validate(&row, 34).is_err());
        row = advance
            .successor(&row, row.deadline_height + 1, false)
            .unwrap();
        let opening = StockRecoveryV1::Reveal(RevealGameInputsV1 {
            reveal: reveal.clone(),
        });
        reveal.payload[0] = 3;
        assert!(
            StockRecoveryV1::Reveal(RevealGameInputsV1 { reveal })
                .validate(&row, 49)
                .is_err()
        );
        row = opening.successor(&row, 50, false).unwrap();
        row = advance
            .successor(&row, row.deadline_height + 1, false)
            .unwrap();
        assert_eq!(row.participants[1].dnf_at_tick, Some(0));
        assert_eq!(
            execution_proofs::derive_stock_settlement_v1(&row)
                .unwrap()
                .1
                .winner_slots,
            vec![0]
        );
    }

    #[test]
    fn only_unstartable_lobby_can_expire_and_refund_original_owner() {
        let mut row = started();
        let expire = StockRecoveryV1::Expire(ExpireGameSessionV1 {
            session_id: row.session_id,
        });
        assert!(expire.validate(&row, row.deadline_height).is_err());
        row.phase = GamePhaseV1::Lobby;
        row.participants.pop();
        row.liability = row.stake.clone();
        row.revision = 2;
        row.checkpoint = None;
        row.roster_hash = Hash::new([]);
        row.input_commitments.clear();
        row.input_reveals.clear();
        row.dispute_root = game_dispute_root_v1(&row);
        assert!(expire.validate(&row, row.deadline_height - 1).is_err());
        let mut refunded = expire
            .successor(&row, row.deadline_height + 1, true)
            .unwrap();
        assert!(refunded.liability.is_zero());
        refunded.payout_claims[0].slot = 1;
        assert!(validate_stock_refund_v1(&refunded).is_err());
        let pending = expire
            .successor(&row, row.deadline_height + 1, false)
            .unwrap();
        assert_eq!(pending.liability, row.stake);
        let mut claimed = pending.clone();
        claimed.revision += 1;
        claimed.liability = Quantity::zero();
        claimed.payout_claims[0].remaining = Quantity::zero();
        verify_claim_transition(
            &pending,
            &claimed,
            &ClaimGamePayoutV1 {
                session_id: row.session_id,
                slot: 0,
                amount: row.stake,
                destination: row.participants[0].account.clone(),
            },
        )
        .unwrap();
    }
}
