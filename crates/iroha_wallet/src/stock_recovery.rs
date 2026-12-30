//! Independent read-side checks for Stock disputes. An approved operation must
//! also execute successfully and reproduce the exact authenticated next row.
use super::*;
use iroha_data_model::{
    game::{
        GAME_CHECKPOINT_WINDOW_BLOCKS_V1, GAME_CHECKPOINT_WINDOW_MS_V1,
        GAME_INPUT_WINDOW_BLOCKS_V1, GAME_INPUT_WINDOW_MS_V1, GameAccessV1, GameAdmissionBodyV1,
        GameCommitmentSetV1, GameForcedBatchV1, GameOutcomeV1, GamePayoutClaimV1,
        GameTranscriptAnchorV1, game_commitment_set_hash_v1, game_input_commitment_v1,
        game_input_message_hash_v1, game_message_hash_v1, game_roster_hash_v1,
        replay_game_dispute_root_v1,
    },
    isi::game::{
        AdvanceGameDeadlineV1, ChallengeGameSessionV1, CommitGameInputsV1, CommitStockCheckpointV1,
        ExpireGameSessionV1, RevealGameInputsV1,
    },
};

/// A single native operation that never admits a participant or changes a stake.
#[derive(Clone)]
pub enum StockRecoveryV1 {
    /// Publish a certificate that every original driver signed for a later tick. It
    /// ends a cooperative race, and it answers a dispute in any open phase.
    Checkpoint(CommitStockCheckpointV1),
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
    row: &ReplayGameSessionV1,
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

/// Commitments that a dispute must open. A removed driver has none.
fn pending_controls(row: &ReplayGameSessionV1, pending: &GameCommitmentSetV1) -> Vec<Option<Hash>> {
    pending
        .commitments
        .iter()
        .zip(&row.participants)
        .map(|(commitment, player)| player.dnf_at_tick.is_none().then_some(*commitment))
        .collect()
}

/// Check the controls that every original driver committed to after the newest
/// certificate. A dispute opens exactly these controls, so no driver can choose
/// others after seeing an opponent's.
fn validate_pending(row: &ReplayGameSessionV1, pending: &GameCommitmentSetV1) -> Result<()> {
    let certificate = &row
        .checkpoint
        .as_ref()
        .ok_or_else(|| eyre!("missing Stock checkpoint"))?
        .checkpoint;
    let players = row.participants.len();
    // The certified tick count is also the first tick of the next input batch.
    let at_frontier = pending.start_tick == certificate.tick && pending.start_tick == row.next_tick;
    ensure!(
        pending.session_id == row.session_id
            && pending.epoch == row.epoch
            && at_frontier
            && pending.parent_transcript_root == certificate.transcript_root
            && !certificate.terminal
            && pending.commitments.len() == players
            && pending.signatures.len() == players
            && match row.phase {
                GamePhaseV1::Playing | GamePhaseV1::SelectingCheckpoint => true,
                GamePhaseV1::ForcedReveal =>
                    row.input_commitments == pending_controls(row, pending),
                _ => false,
            },
        "Stock pending controls do not extend the newest certificate"
    );
    let digest = game_commitment_set_hash_v1(&row.network_id, pending);
    ensure!(
        pending
            .signatures
            .iter()
            .zip(&row.participants)
            .enumerate()
            .all(|(slot, (signed, player))| {
                usize::from(signed.slot) == slot
                    && player.input_key.try_algorithm() == Ok(Algorithm::MlDsa)
                    && signed.signature.payload().len() == Algorithm::MlDsa.signature_payload_len()
                    && signed
                        .signature
                        .verify(&player.input_key, digest.as_ref())
                        .is_ok()
            }),
        "Stock pending controls lack an original driver's signature"
    );
    Ok(())
}

pub(super) fn validate_dispute(row: &ReplayGameSessionV1) -> Result<()> {
    ensure!(
        row.profile_id == stock_replay_profile_id_v1()
            && row.manifest.application_id == stock_application_id_v1()
            && matches!(row.manifest.access, GameAccessV1::Public)
            && row.manifest.payout_policy == GamePayoutPolicyV1::EqualWinnersOrRefund
            && !row.stake.is_zero()
            && row.payout_scale <= 28
            && row.deadline_height != 0,
        "unsupported Stock recovery record"
    );
    if let Some(pending) = &row.pending_certificate {
        validate_pending(row, pending)?;
    }
    execution_proofs::validate_retained_stock_history_v1(row)
        .map_err(|_| eyre!("invalid Stock recovery history"))
}

/// Reconstruct the only eligible predecessor and the exact original refund.
///
/// # Errors
/// Rejects an early cancellation, changed roster, surplus liability or unearned claim.
pub fn validate_stock_refund_v1(row: &ReplayGameSessionV1) -> Result<()> {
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
                    &GameAdmissionBodyV1::from_replay_session(row)
                )
            && row.dispute_root == replay_game_dispute_root_v1(row)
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
    original.dispute_root = replay_game_dispute_root_v1(&original);
    validate_stock_lobby_v1(&original)
}

/// Apply the ledger's own rule for a new dispute phase.
fn open_window(
    row: &mut ReplayGameSessionV1,
    (height, time_ms): (u64, u64),
    (blocks, minimum_ms): (u64, u64),
) -> Result<()> {
    row.deadline_height = height
        .checked_add(blocks)
        .ok_or_else(|| eyre!("Stock deadline overflow"))?;
    row.deadline_ms = time_ms
        .checked_add(minimum_ms)
        .ok_or_else(|| eyre!("Stock deadline overflow"))?;
    Ok(())
}
const INPUT_WINDOW: (u64, u64) = (GAME_INPUT_WINDOW_BLOCKS_V1, GAME_INPUT_WINDOW_MS_V1);
const CHECKPOINT_WINDOW: (u64, u64) = (
    GAME_CHECKPOINT_WINDOW_BLOCKS_V1,
    GAME_CHECKPOINT_WINDOW_MS_V1,
);

fn finish_batch(row: &mut ReplayGameSessionV1, at: (u64, u64)) -> Result<()> {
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
    row.pending_certificate = None;
    row.input_commitments.fill(None);
    row.next_tick += u32::from(row.manifest.batch_ticks);
    row.epoch += 1;
    // The caller replays the complete history, which must reproduce this state.
    let over =
        execution_proofs::advance_stock_state_v1(row).map_err(|_| eyre!("invalid Stock batch"))?;
    row.phase = if over {
        GamePhaseV1::AwaitingProof
    } else {
        GamePhaseV1::ForcedCommit
    };
    open_window(row, at, INPUT_WINDOW)
}

/// The result that a session's terminal certificate decides. Returns `None` while
/// the newest certificate leaves the race open.
///
/// # Errors
/// Rejects a missing certificate or one that does not reproduce the signed history.
pub fn stock_certificate_outcome_v1(row: &ReplayGameSessionV1) -> Result<Option<GameOutcomeV1>> {
    let certificate = row
        .checkpoint
        .as_ref()
        .ok_or_else(|| eyre!("missing Stock checkpoint"))?;
    if !certificate.checkpoint.terminal {
        return Ok(None);
    }
    // A challenge window stays open after a terminal certificate. The result is
    // already fixed, because no later certificate or removal can change it.
    let mut sealed = row.clone();
    sealed.phase = GamePhaseV1::AwaitingProof;
    let (_, outcome) = execution_proofs::derive_stock_settlement_v1(&sealed)
        .map_err(|_| eyre!("Stock checkpoint did not yield a signed terminal history"))?;
    Ok(Some(outcome))
}

/// Resumption certifies exactly the forced batch that opened the current epoch.
fn resumes(row: &ReplayGameSessionV1, tick: u32) -> bool {
    row.phase == GamePhaseV1::ForcedCommit
        && tick == row.next_tick
        && row.forced_batches.last().is_some_and(|batch| {
            batch
                .start_tick
                .checked_add(u32::from(row.manifest.batch_ticks))
                == Some(tick)
                && batch.epoch.checked_add(1) == Some(row.epoch)
        })
        && row
            .checkpoint
            .as_ref()
            .is_none_or(|old| old.checkpoint.tick < tick)
        && row.input_commitments.iter().all(Option::is_none)
}

impl StockRecoveryV1 {
    /// Independently validate one proposed operation against an authenticated
    /// source at the earliest possible execution height and the current time.
    /// Returns the row that it would leave. The observed receipt must be checked
    /// again using the height and creation time of its actual block.
    ///
    /// # Errors
    /// Rejects invalid or stale signatures, phases, openings and deadlines.
    pub fn validate(
        &self,
        source: &ReplayGameSessionV1,
        tip: u64,
        now_ms: u64,
    ) -> Result<ReplayGameSessionV1> {
        let height = tip
            .checked_add(1)
            .ok_or_else(|| eyre!("Stock height overflow"))?;
        self.successor(source, (height, now_ms), false)
    }

    fn successor(
        &self,
        old: &ReplayGameSessionV1,
        at: (u64, u64),
        paid: bool,
    ) -> Result<ReplayGameSessionV1> {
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
        let (height, time_ms) = at;
        let expired = old.deadline_passed(height, time_ms);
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
                    &GameAdmissionBodyV1::from_replay_session(old),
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
            Self::Checkpoint(body) => {
                let tick = body.checkpoint.checkpoint.tick;
                let forced = matches!(old.phase, ForcedCommit | ForcedReveal);
                ensure!(
                    body.session_id == old.session_id
                        && (forced
                            || old.phase == Playing
                            || (old.phase == SelectingCheckpoint && !expired))
                        && (tick > old.next_tick
                            || resumes(old, tick)
                            || (!forced && tick == old.next_tick && body.frontier.is_some())),
                    "unexpected Stock checkpoint"
                );
                row.simulation_state =
                    execution_proofs::accept_stock_checkpoint_v1(old, &body.checkpoint)
                        .map_err(|_| eyre!("invalid Stock replay"))?;
                row.next_tick = tick;
                row.checkpoint = Some(body.checkpoint.clone());
                row.pending_certificate.clone_from(&body.frontier);
                if forced {
                    row.input_commitments.fill(None);
                    row.input_reveals.fill(None);
                    row.phase = Playing;
                    // A resumed race has no minimum time. A driver can dispute it at once.
                    open_window(&mut row, (height, 0), (300, 0))?;
                }
                if row.phase == Playing && body.checkpoint.checkpoint.terminal {
                    row.phase = AwaitingProof;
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
                open_window(&mut row, at, CHECKPOINT_WINDOW)?;
            }
            Self::Advance(body) => {
                ensure!(
                    body.session_id == old.session_id && expired,
                    "Stock deadline has not passed"
                );
                match old.phase {
                    Playing => {
                        row.phase = SelectingCheckpoint;
                        open_window(&mut row, at, CHECKPOINT_WINDOW)?;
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
                        row.phase = if old.phase == ForcedCommit {
                            ForcedReveal
                        } else if let Some(pending) = &old.pending_certificate {
                            row.input_commitments = pending_controls(old, pending);
                            ForcedReveal
                        } else {
                            ForcedCommit
                        };
                        open_window(&mut row, at, INPUT_WINDOW)?;
                    }
                    ForcedReveal => finish_batch(&mut row, at)?,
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
                    open_window(&mut row, at, INPUT_WINDOW)?;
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
                    finish_batch(&mut row, at)?;
                }
            }
        }
        row.revision = row
            .revision
            .checked_add(1)
            .ok_or_else(|| eyre!("Stock revision overflow"))?;
        row.dispute_root = replay_game_dispute_root_v1(&row);
        if row.phase == Cancelled {
            validate_stock_refund_v1(&row)?;
        } else {
            validate_dispute(&row)?;
        }
        Ok(row)
    }
}

/// Compare the terms that no step may change once every driver is admitted.
fn same_race(old: &ReplayGameSessionV1, row: &ReplayGameSessionV1) -> bool {
    old.network_id == row.network_id
        && old.session_id == row.session_id
        && old.manifest == row.manifest
        && old.asset_definition == row.asset_definition
        && old.stake == row.stake
        && old.payout_scale == row.payout_scale
        && old.custody == row.custody
        && old.participants.len() == row.participants.len()
        && old
            .participants
            .iter()
            .zip(&row.participants)
            .all(|(a, b)| {
                a.account == b.account
                    && a.input_key == b.input_key
                    && a.application_data == b.application_data
            })
}

impl StockRecoveryV1 {
    /// Bind a successful execution to the row that its block left.
    ///
    /// Anyone can pay for a step in the same race. A rival's challenge can land
    /// between the approval and the execution of a certificate. The revision counts
    /// every step, so the exact successor is required when no other step intervened.
    /// Otherwise the row must keep the approved terms and the published controls.
    fn verify_transition(
        &self,
        old: &ReplayGameSessionV1,
        row: &ReplayGameSessionV1,
        at: (u64, u64),
    ) -> Result<()> {
        if row.revision <= old.revision.saturating_add(1) {
            ensure!(
                &self.successor(old, at, row.liability.is_zero())? == row,
                "Stock recovery receipt differs from approved transition"
            );
            return Ok(());
        }
        let (session_id, kept) = match self {
            // Certified controls stay until their batch or a later certificate
            // moves the race beyond them.
            Self::Checkpoint(body) => (
                body.session_id,
                body.frontier.as_ref().is_none_or(|pending| {
                    row.next_tick > pending.start_tick || row.pending_certificate == body.frontier
                }) && row.checkpoint.as_ref().is_some_and(|newest| {
                    newest.checkpoint.tick >= body.checkpoint.checkpoint.tick
                        && newest.replay.starts_with(&body.checkpoint.replay)
                }),
            ),
            Self::Expire(body) => (body.session_id, row.phase == GamePhaseV1::Cancelled),
            Self::Challenge(body) => (body.session_id, body.epoch <= row.epoch),
            Self::Commit(body) => (body.input.session_id, body.input.epoch <= row.epoch),
            Self::Reveal(body) => (body.reveal.session_id, body.reveal.epoch <= row.epoch),
            Self::Advance(body) => (body.session_id, true),
        };
        ensure!(
            session_id == row.session_id
                && kept
                && same_race(old, row)
                && row.epoch >= old.epoch
                && row.next_tick >= old.next_tick,
            "Stock race no longer contains the approved step"
        );
        Ok(())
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
        let op = select!(CommitStockCheckpointV1 => Checkpoint,
            ChallengeGameSessionV1 => Challenge, CommitGameInputsV1 => Commit,
            RevealGameInputsV1 => Reveal, AdvanceGameDeadlineV1 => Advance, ExpireGameSessionV1 => Expire);
        ensure!(
            before.block.height() < self.block.height(),
            "Stock recovery receipt is not later than its approval"
        );
        let at = (self.block.height(), self.block.header().creation_time_ms);
        op.verify_transition(before.session, self.session, at)?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{key, started};
    use super::*;

    /// Tests that count blocks use slow ones, so the height deadline is the later one.
    const fn ms(height: u64) -> u64 {
        height * 10_000
    }
    const fn block(height: u64) -> (u64, u64) {
        (height, ms(height))
    }
    use iroha_data_model::{
        game::{
            GameInputCommitmentV1, GameInputRevealV1, GameSlotSignatureV1, SignedStockCheckpointV1,
            stock::stock_checkpoint_message_v1,
        },
        sumeragi_finality::test_fixtures::NativeFinalityFixture,
    };

    #[test]
    fn a_step_stays_open_until_both_its_blocks_and_its_time_have_passed() {
        let network = NativeFinalityFixture::start_pq("stock-window").network_id();
        let mut row = started(network);
        let session_id = row.session_id;
        let digest = game_message_hash_v1(&network, "challenge", &(session_id, 0_u64, 0_u8));
        let challenge = StockRecoveryV1::Challenge(ChallengeGameSessionV1 {
            session_id,
            epoch: 0,
            slot: 0,
            signature: Signature::new(key(16).private_key(), digest.as_ref()),
        });
        row = challenge.successor(&row, (2, 5_000), false).unwrap();
        assert_eq!((row.deadline_height, row.deadline_ms), (32, 185_000));
        let advance = StockRecoveryV1::Advance(AdvanceGameDeadlineV1 { session_id });
        // Paid blocks, idle time, and finally both.
        assert!(advance.validate(&row, 9_000, 185_000).is_err());
        assert!(advance.validate(&row, 31, 900_000).is_err());
        let open = advance.validate(&row, 32, 185_001).unwrap();
        assert_eq!(open.phase, GamePhaseV1::ForcedCommit);
        assert_eq!((open.deadline_height, open.deadline_ms), (48, 275_001));
    }

    #[test]
    fn challenge_commit_reveal_and_forced_dnf() {
        let mut row = started(NativeFinalityFixture::start_pq("stock-dispute").network_id());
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
        challenge.validate(&row, 1, ms(2)).unwrap();
        row = challenge.successor(&row, block(2), false).unwrap();
        assert!(challenge.validate(&row, 2, ms(3)).is_err());
        let advance = StockRecoveryV1::Advance(AdvanceGameDeadlineV1 { session_id });
        assert!(
            advance
                .validate(&row, row.deadline_height - 1, ms(row.deadline_height))
                .is_err()
        );
        row = advance
            .successor(&row, block(row.deadline_height + 1), false)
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
                .validate(&row, 33, ms(34))
                .is_err()
        );
        input.signature = sign(game_input_message_hash_v1(&row.network_id, &input));
        let commit = StockRecoveryV1::Commit(CommitGameInputsV1::new(input));
        row = commit.successor(&row, block(34), false).unwrap();
        assert!(commit.validate(&row, 34, ms(35)).is_err());
        row = advance
            .successor(&row, block(row.deadline_height + 1), false)
            .unwrap();
        let opening = StockRecoveryV1::Reveal(RevealGameInputsV1 {
            reveal: reveal.clone(),
        });
        reveal.payload[0] = 3;
        assert!(
            StockRecoveryV1::Reveal(RevealGameInputsV1 { reveal })
                .validate(&row, 49, ms(50))
                .is_err()
        );
        row = opening.successor(&row, block(50), false).unwrap();
        row = advance
            .successor(&row, block(row.deadline_height + 1), false)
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

    /// A certificate over the first `ticks` in which only the first driver accelerates.
    fn certificate(row: &ReplayGameSessionV1, ticks: usize) -> CommitStockCheckpointV1 {
        let replay = [1, 0].repeat(ticks);
        let mut signed = SignedStockCheckpointV1 {
            checkpoint: execution_proofs::derive_stock_checkpoint_v1(row, &replay).unwrap(),
            signatures: Vec::new(),
            replay,
        };
        let message = stock_checkpoint_message_v1(row, &signed);
        signed.signatures = (0..2)
            .map(|slot| GameSlotSignatureV1 {
                slot,
                signature: Signature::new(key(16 + slot).private_key(), &message),
            })
            .collect();
        CommitStockCheckpointV1::new(row.session_id, signed, None)
    }

    /// Commit and open one batch for `slot` against the current forced step.
    fn controls(row: &ReplayGameSessionV1, slot: u8) -> (StockRecoveryV1, StockRecoveryV1) {
        let reveal = GameInputRevealV1 {
            session_id: row.session_id,
            slot,
            epoch: row.epoch,
            start_tick: row.next_tick,
            payload: [1 - slot, 0].repeat(6),
            salt: Hash::new([slot]),
        };
        let mut input = GameInputCommitmentV1 {
            session_id: row.session_id,
            slot,
            epoch: row.epoch,
            start_tick: row.next_tick,
            commitment: game_input_commitment_v1(&row.network_id, &reveal),
            signature: Signature::from_bytes(&[]),
        };
        input.signature = Signature::new(
            key(16 + slot).private_key(),
            game_input_message_hash_v1(&row.network_id, &input).as_ref(),
        );
        (
            StockRecoveryV1::Commit(CommitGameInputsV1::new(input)),
            StockRecoveryV1::Reveal(RevealGameInputsV1 { reveal }),
        )
    }

    fn dispute(row: &ReplayGameSessionV1) -> ReplayGameSessionV1 {
        StockRecoveryV1::Challenge(ChallengeGameSessionV1 {
            session_id: row.session_id,
            epoch: row.epoch,
            slot: 1,
            signature: Signature::new(
                key(17).private_key(),
                game_message_hash_v1(
                    &row.network_id,
                    "challenge",
                    &(row.session_id, row.epoch, 1_u8),
                )
                .as_ref(),
            ),
        })
        .successor(row, block(10), false)
        .unwrap()
    }

    #[test]
    fn a_later_joint_certificate_answers_every_open_dispute_phase() {
        let playing = started(NativeFinalityFixture::start_pq("stock-dispute").network_id());
        let session_id = playing.session_id;
        let advance = StockRecoveryV1::Advance(AdvanceGameDeadlineV1 { session_id });
        let selecting = dispute(&playing);
        let commit = advance
            .successor(&selecting, block(selecting.deadline_height + 1), false)
            .unwrap();
        let (first, _) = controls(&commit, 0);
        let committed = first.successor(&commit, block(50), false).unwrap();
        let reveal = advance
            .successor(&committed, block(committed.deadline_height + 1), false)
            .unwrap();
        assert_eq!(reveal.phase, GamePhaseV1::ForcedReveal);

        for row in [&playing, &selecting, &committed, &reveal] {
            let body = certificate(row, 60);
            let checkpoint = StockRecoveryV1::Checkpoint(body.clone());
            let forced = row.phase == committed.phase || row.phase == reveal.phase;
            // The selection window closes. A forced step stays open until it resolves.
            assert_eq!(
                checkpoint
                    .validate(row, row.deadline_height, ms(row.deadline_height + 1))
                    .is_err(),
                row.phase == GamePhaseV1::SelectingCheckpoint
            );
            let next = checkpoint.successor(row, block(20), false).unwrap();
            assert_eq!((next.epoch, next.next_tick), (0, 60));
            assert_eq!(next.revision, row.revision + 1);
            assert!(next.input_commitments.iter().all(Option::is_none));
            assert!(stock_certificate_outcome_v1(&next).unwrap().is_none());
            if forced {
                assert_eq!(
                    (next.phase, next.deadline_height),
                    (GamePhaseV1::Playing, 320)
                );
            } else {
                assert_eq!(
                    (next.phase, next.deadline_height),
                    (row.phase, row.deadline_height)
                );
            }
            assert!(checkpoint.validate(&next, 20, ms(21)).is_err());

            let mut unsigned = body.clone();
            unsigned.checkpoint.signatures.pop();
            let mut forged = body.clone();
            forged.checkpoint.signatures[1].signature =
                forged.checkpoint.signatures[0].signature.clone();
            let mut other = body.clone();
            other.session_id = Hash::new(b"another race");
            let mut rewritten = body;
            rewritten.checkpoint.replay[0] = 0;
            for body in [unsigned, forged, other, rewritten] {
                assert!(
                    StockRecoveryV1::Checkpoint(body)
                        .validate(row, 20, ms(21))
                        .is_err()
                );
            }

            let finish = StockRecoveryV1::Checkpoint(certificate(
                row,
                usize::try_from(row.manifest.max_ticks).unwrap(),
            ));
            let finished = finish.successor(row, block(20), false).unwrap();
            assert_eq!(
                finished.phase,
                if row.phase == GamePhaseV1::SelectingCheckpoint {
                    GamePhaseV1::SelectingCheckpoint
                } else {
                    GamePhaseV1::AwaitingProof
                }
            );
            let outcome = stock_certificate_outcome_v1(&finished).unwrap().unwrap();
            assert_eq!(outcome.winner_slots, [0]);
        }
    }

    /// Both drivers certify `tick` together with the controls that follow it.
    fn certified_controls(
        row: &ReplayGameSessionV1,
        ticks: usize,
    ) -> (CommitStockCheckpointV1, [StockRecoveryV1; 2]) {
        let mut body = certificate(row, ticks);
        let reveals = [0_u8, 1].map(|slot| GameInputRevealV1 {
            session_id: row.session_id,
            slot,
            epoch: row.epoch,
            start_tick: body.checkpoint.checkpoint.tick,
            payload: [1 - slot, 0].repeat(6),
            salt: Hash::new([slot]),
        });
        let mut pending = GameCommitmentSetV1 {
            session_id: row.session_id,
            epoch: row.epoch,
            start_tick: body.checkpoint.checkpoint.tick,
            parent_transcript_root: body.checkpoint.checkpoint.transcript_root,
            commitments: reveals
                .iter()
                .map(|reveal| game_input_commitment_v1(&row.network_id, reveal))
                .collect(),
            signatures: Vec::new(),
        };
        sign_pending(row, &mut pending);
        body.frontier = Some(pending);
        let reveals = reveals.map(|reveal| StockRecoveryV1::Reveal(RevealGameInputsV1 { reveal }));
        (body, reveals)
    }

    fn sign_pending(row: &ReplayGameSessionV1, pending: &mut GameCommitmentSetV1) {
        let digest = game_commitment_set_hash_v1(&row.network_id, pending);
        pending.signatures = (0..2)
            .map(|slot| GameSlotSignatureV1 {
                slot,
                signature: Signature::new(key(16 + slot).private_key(), digest.as_ref()),
            })
            .collect();
    }

    #[test]
    fn certified_pending_controls_open_without_a_new_commitment() {
        let playing = started(NativeFinalityFixture::start_pq("stock-dispute").network_id());
        let advance = StockRecoveryV1::Advance(AdvanceGameDeadlineV1 {
            session_id: playing.session_id,
        });
        let (body, [first, second]) = certified_controls(&playing, 60);
        let install = StockRecoveryV1::Checkpoint(body.clone());
        // An opponent can install them before the challenge or in its window.
        let installed = install.successor(&playing, block(9), false).unwrap();
        let selecting = dispute(&installed);
        let late = install
            .successor(&dispute(&playing), block(11), false)
            .unwrap();
        for row in [&installed, &selecting, &late] {
            assert_eq!(row.pending_certificate, body.frontier);
            validate_dispute(row).unwrap();
            assert!(
                install.validate(row, 11, ms(12)).is_err(),
                "an exact repeat"
            );
        }
        let certified = |row: &ReplayGameSessionV1| {
            advance
                .successor(row, block(row.deadline_height + 1), false)
                .unwrap()
        };
        let opening = certified(&selecting);
        assert_eq!(opening.phase, GamePhaseV1::ForcedReveal);
        assert_eq!(
            certified(&late).input_commitments,
            opening.input_commitments
        );

        // Both drivers open the controls that they signed, and the race goes on.
        let at = opening.deadline_height;
        let half = first.successor(&opening, block(at), false).unwrap();
        let resolved = second.successor(&half, block(at), false).unwrap();
        assert_eq!((resolved.epoch, resolved.next_tick), (1, 66));
        assert_eq!(resolved.phase, GamePhaseV1::ForcedCommit);
        assert!(resolved.pending_certificate.is_none());
        // Whoever withholds the opening leaves. The driver who opened wins.
        let expired = advance.successor(&half, block(at + 1), false).unwrap();
        assert_eq!(expired.participants[1].dnf_at_tick, Some(60));
        assert!(expired.pending_certificate.is_none());
        let (_, outcome) = execution_proofs::derive_stock_settlement_v1(&expired).unwrap();
        assert_eq!(outcome.winner_slots, [0]);
        // A later joint certificate still ends the forced phase.
        let later = StockRecoveryV1::Checkpoint(certificate(&half, 72));
        let resumed = later.successor(&half, block(at), false).unwrap();
        assert_eq!(resumed.phase, GamePhaseV1::Playing);
        assert!(resumed.pending_certificate.is_none());
        assert!(
            StockRecoveryV1::Checkpoint(certificate(&playing, 60))
                .validate(&half, at - 1, ms(at))
                .is_err()
        );

        // The receipt of an installed set survives every later honest step.
        for row in [&selecting, &half, &resolved, &expired, &resumed] {
            install.verify_transition(&playing, row, block(at)).unwrap();
        }
        let mut dropped = selecting.clone();
        dropped.pending_certificate = None;
        assert!(
            install
                .verify_transition(&playing, &dropped, block(at))
                .is_err()
        );
    }

    #[test]
    fn pending_controls_need_every_driver_and_the_newest_certificate() {
        let playing = started(NativeFinalityFixture::start_pq("stock-dispute").network_id());
        let (body, _) = certified_controls(&playing, 60);
        let selecting = dispute(
            &StockRecoveryV1::Checkpoint(body.clone())
                .successor(&playing, block(9), false)
                .unwrap(),
        );
        let pending = body.frontier.as_ref().unwrap();
        validate_pending(&selecting, pending).unwrap();
        let mut advanced = selecting.clone();
        advanced.next_tick += 1;
        assert!(validate_pending(&advanced, pending).is_err());
        let mut stale = selecting.clone();
        stale.checkpoint.as_mut().unwrap().checkpoint.tick -= 1;
        assert!(validate_pending(&stale, pending).is_err());
        let mut ahead = selecting.clone();
        ahead.checkpoint.as_mut().unwrap().checkpoint.tick += 1;
        assert!(validate_pending(&ahead, pending).is_err());
        type Change = fn(&mut GameCommitmentSetV1);
        // A full signature set cannot repair a wrong scope.
        let scopes: [Change; 5] = [
            |set| set.session_id = Hash::new(b"another race"),
            |set| set.epoch += 1,
            |set| set.start_tick += 6,
            |set| set.parent_transcript_root = Hash::new(b"another history"),
            |set| set.commitments.truncate(1),
        ];
        // The original scope needs the original signature of every driver.
        let signatures: [Change; 4] = [
            |set| set.signatures.truncate(1),
            |set| set.signatures.swap(0, 1),
            |set| set.signatures[1].signature = set.signatures[0].signature.clone(),
            |set| set.commitments[1] = Hash::new(b"other controls"),
        ];
        let changes = scopes
            .into_iter()
            .map(|change| (change, true))
            .chain(signatures.into_iter().map(|change| (change, false)));
        for (index, (change, resign)) in changes.enumerate() {
            let mut pending = body.frontier.clone().unwrap();
            change(&mut pending);
            if resign {
                sign_pending(&playing, &mut pending);
            }
            let mut changed = body.clone();
            changed.frontier = Some(pending.clone());
            assert!(
                StockRecoveryV1::Checkpoint(changed)
                    .validate(&playing, 8, ms(9))
                    .is_err(),
                "{index}"
            );
            // Neither can a record that the wallet reads carry the change.
            let mut row = selecting.clone();
            row.pending_certificate = Some(pending);
            row.dispute_root = replay_game_dispute_root_v1(&row);
            assert!(validate_dispute(&row).is_err(), "{index}");
        }
        // Controls after the finish and controls in a wrong phase are refused.
        let ticks = usize::try_from(playing.manifest.max_ticks).unwrap();
        let (finished, _) = certified_controls(&playing, ticks);
        assert!(
            StockRecoveryV1::Checkpoint(finished)
                .validate(&playing, 8, ms(9))
                .is_err()
        );
        let mut row = selecting;
        row.phase = GamePhaseV1::ForcedCommit;
        assert!(validate_dispute(&row).is_err());
        row.phase = GamePhaseV1::ForcedReveal;
        assert!(validate_dispute(&row).is_err());
    }

    #[test]
    fn a_receipt_survives_steps_that_other_payers_add() {
        let playing = started(NativeFinalityFixture::start_pq("stock-dispute").network_id());
        // The rival's challenge executes just before the approved final certificate.
        let finish = StockRecoveryV1::Checkpoint(certificate(
            &playing,
            usize::try_from(playing.manifest.max_ticks).unwrap(),
        ));
        let alone = finish.successor(&playing, block(11), false).unwrap();
        finish
            .verify_transition(&playing, &alone, block(11))
            .unwrap();
        let challenged = dispute(&playing);
        let after = finish.successor(&challenged, block(11), false).unwrap();
        assert_eq!(after.revision, playing.revision + 2);
        finish
            .verify_transition(&playing, &after, block(11))
            .unwrap();

        // The same revision step must still match exactly.
        let mut altered = alone;
        altered.deadline_height += 1;
        assert!(
            finish
                .verify_transition(&playing, &altered, block(11))
                .is_err()
        );
        // Intervening steps cannot drop the certificate or change the terms.
        let mut lost = after.clone();
        lost.checkpoint.clone_from(&playing.checkpoint);
        let mut shorter = after.clone();
        shorter.checkpoint = Some(certificate(&playing, 60).checkpoint);
        let mut stake = after.clone();
        stake.stake = 4_u32.into();
        let mut owner = after.clone();
        owner.participants[1].account = owner.custody.clone();
        let mut removed = after.clone();
        removed.participants.pop();
        for row in [lost, shorter, stake, owner, removed] {
            assert!(finish.verify_transition(&playing, &row, block(11)).is_err());
        }

        // Both drivers commit from the same reviewed record in one block.
        let advance = StockRecoveryV1::Advance(AdvanceGameDeadlineV1 {
            session_id: playing.session_id,
        });
        let open = advance
            .successor(&challenged, block(challenged.deadline_height + 1), false)
            .unwrap();
        let (first, _) = controls(&open, 0);
        let (second, _) = controls(&open, 1);
        let both = second
            .successor(
                &first.successor(&open, block(50), false).unwrap(),
                block(50),
                false,
            )
            .unwrap();
        first.verify_transition(&open, &both, block(50)).unwrap();
        second.verify_transition(&open, &both, block(50)).unwrap();
        let StockRecoveryV1::Commit(mut other) = first else {
            unreachable!()
        };
        other.input.session_id = Hash::new(b"another race");
        assert!(
            StockRecoveryV1::Commit(other)
                .verify_transition(&open, &both, block(50))
                .is_err()
        );
    }

    #[test]
    fn a_resolved_batch_needs_a_certificate_from_the_new_epoch() {
        let playing = started(NativeFinalityFixture::start_pq("stock-dispute").network_id());
        let advance = StockRecoveryV1::Advance(AdvanceGameDeadlineV1 {
            session_id: playing.session_id,
        });
        let selecting = dispute(&playing);
        let mut row = advance
            .successor(&selecting, block(selecting.deadline_height + 1), false)
            .unwrap();
        let old = StockRecoveryV1::Checkpoint(certificate(&row, 60));
        let steps = [controls(&row, 0), controls(&row, 1)];
        for (commit, _) in &steps {
            row = commit.successor(&row, block(50), false).unwrap();
        }
        for (_, reveal) in &steps {
            row = reveal.successor(&row, block(51), false).unwrap();
        }
        assert_eq!((row.epoch, row.next_tick), (1, 6));
        assert!(old.validate(&row, 52, ms(53)).is_err());
        let resume = StockRecoveryV1::Checkpoint(certificate(&row, 6));
        let resumed = resume.successor(&row, block(52), false).unwrap();
        assert_eq!(resumed.phase, GamePhaseV1::Playing);
        assert!(resume.validate(&resumed, 53, ms(54)).is_err());
        // A new commitment needs a certificate that goes beyond the resolved batch.
        let (commit, _) = controls(&row, 0);
        let pending = commit.successor(&row, block(52), false).unwrap();
        assert!(resume.validate(&pending, 53, ms(54)).is_err());
        StockRecoveryV1::Checkpoint(certificate(&pending, 12))
            .validate(&pending, 53, ms(54))
            .unwrap();
    }

    /// The ledger settles from its retained race state. The wallet replays the race,
    /// so it never approves a step on a record with any other state.
    #[test]
    fn a_retained_race_state_must_match_the_signed_history() {
        let playing = started(NativeFinalityFixture::start_pq("stock-dispute").network_id());
        let certified = StockRecoveryV1::Checkpoint(certificate(&playing, 60))
            .successor(&playing, block(9), false)
            .unwrap();
        let selecting = dispute(&certified);
        let advance = StockRecoveryV1::Advance(AdvanceGameDeadlineV1 {
            session_id: playing.session_id,
        });
        advance
            .successor(&selecting, block(selecting.deadline_height + 1), false)
            .unwrap();
        assert_ne!(certified.simulation_state, playing.simulation_state);
        assert_eq!(selecting.simulation_state, certified.simulation_state);

        let mut changed = certified.simulation_state.clone();
        *changed.last_mut().unwrap() ^= 1;
        let mut longer = certified.simulation_state.clone();
        longer.push(0);
        for state in [playing.simulation_state.clone(), changed, longer, vec![]] {
            let mut row = selecting.clone();
            row.simulation_state = state;
            row.dispute_root = replay_game_dispute_root_v1(&row);
            assert!(validate_dispute(&row).is_err());
            assert!(
                advance
                    .successor(&row, block(row.deadline_height + 1), false)
                    .is_err()
            );
        }
        // The race starts from the ledger's own initial state.
        let mut row = playing;
        row.simulation_state = certified.simulation_state;
        row.dispute_root = replay_game_dispute_root_v1(&row);
        assert!(validate_stock_lobby_v1(&row).is_err());
    }

    /// Write the public vectors that the browser client replays against this
    /// wallet. `STOCK_RECOVERY_FIXTURE` names the file, usually
    /// `sora-cars/scripts/fixtures/stock-recovery.json`. Run it again whenever
    /// the Stock profile or the session record changes.
    #[test]
    #[ignore = "writes the browser recovery vectors to STOCK_RECOVERY_FIXTURE"]
    fn write_browser_recovery_vectors() {
        use iroha_data_model::account::address::ChainDiscriminantGuard;
        use norito::json::{self, Map, Value};

        const CONTROLS: [u8; 6] = [1, 2, 4, 8, 16, 32];
        let path = std::env::var_os("STOCK_RECOVERY_FIXTURE").expect("fixture path");
        let _display = ChainDiscriminantGuard::enter(753);
        let mut playing = started(NativeFinalityFixture::start_pq("stock-recovery").network_id());
        playing.deadline_height = 300;
        playing.dispute_root = replay_game_dispute_root_v1(&playing);
        let session_id = playing.session_id;
        let advance = StockRecoveryV1::Advance(AdvanceGameDeadlineV1 { session_id });
        let expire = |row: &ReplayGameSessionV1| {
            advance
                .successor(row, block(row.deadline_height + 1), false)
                .unwrap()
        };
        let value = |row: &ReplayGameSessionV1| {
            let Value::Object(fields) = json::to_value(row).unwrap() else {
                panic!("a session is an object")
            };
            fields
        };
        let base = value(&playing);
        // Only the fields that differ. The reader keeps the original entrants.
        let vector = |row: &ReplayGameSessionV1| {
            let patch: Map = value(row)
                .into_iter()
                .filter(|(name, field)| name != "participants" && base.get(name) != Some(field))
                .collect();
            let digest = <sha2::Sha256 as sha2::Digest>::digest(row.encode());
            Map::from_iter([
                ("sha256".to_owned(), Value::from(hex::encode(digest))),
                ("patch".to_owned(), Value::Object(patch)),
            ])
        };

        let mut lobby = playing.clone();
        lobby.phase = GamePhaseV1::Lobby;
        lobby.participants.pop();
        lobby.liability = lobby.stake.clone();
        lobby.revision = 2;
        lobby.checkpoint = None;
        lobby.roster_hash = Hash::new([]);
        lobby.input_commitments.clear();
        lobby.input_reveals.clear();
        lobby.simulation_state.clear();
        lobby.dispute_root = replay_game_dispute_root_v1(&lobby);
        let refund = StockRecoveryV1::Expire(ExpireGameSessionV1 { session_id })
            .successor(&lobby, block(lobby.deadline_height + 1), false)
            .unwrap();

        // The second driver disputes and leaves. The first opens one batch.
        let selecting = dispute(&playing);
        let open = expire(&selecting);
        let reveal = GameInputRevealV1 {
            session_id,
            slot: 0,
            epoch: 0,
            start_tick: 0,
            payload: CONTROLS.into_iter().flat_map(|bits| [bits, 0]).collect(),
            salt: Hash::prehashed([3; 32]),
        };
        let mut input = GameInputCommitmentV1 {
            session_id,
            slot: 0,
            epoch: 0,
            start_tick: 0,
            commitment: game_input_commitment_v1(&playing.network_id, &reveal),
            signature: Signature::from_bytes(&[]),
        };
        let digest = game_input_message_hash_v1(&playing.network_id, &input);
        input.signature = Signature::new(key(16).private_key(), digest.as_ref());
        let committed = StockRecoveryV1::Commit(CommitGameInputsV1::new(input))
            .successor(&open, block(open.deadline_height), false)
            .unwrap();
        let revealing = expire(&committed);
        let opened = StockRecoveryV1::Reveal(RevealGameInputsV1 { reveal })
            .successor(&revealing, block(revealing.deadline_height), false)
            .unwrap();
        let dnf = expire(&opened);

        let cases = [
            ("ExpireGameSessionV1", &lobby, lobby.deadline_height),
            ("ChallengeGameSessionV1", &playing, 2),
            (
                "AdvanceGameDeadlineV1",
                &selecting,
                selecting.deadline_height,
            ),
            ("CommitGameInputsV1", &open, open.deadline_height - 15),
            (
                "AdvanceGameDeadlineV1",
                &committed,
                committed.deadline_height,
            ),
            (
                "RevealGameInputsV1",
                &revealing,
                revealing.deadline_height - 15,
            ),
            ("AdvanceGameDeadlineV1", &opened, opened.deadline_height),
        ]
        .into_iter()
        .map(|(operation, row, tip)| {
            let mut case = vector(row);
            case.insert("operation".to_owned(), Value::from(operation));
            case.insert("tip".to_owned(), Value::from(tip));
            let entrants = u64::try_from(row.participants.len()).unwrap();
            case.insert("entrants".to_owned(), Value::from(entrants));
            Value::Object(case)
        })
        .collect();

        // An opponent installs the controls that both drivers signed.
        let (body, [StockRecoveryV1::Reveal(opening), _]) = certified_controls(&playing, 60) else {
            panic!("expected both openings")
        };
        let installed = StockRecoveryV1::Checkpoint(body)
            .successor(&playing, block(9), false)
            .unwrap();
        let pending = expire(&dispute(&installed));
        let mut certified = vector(&pending);
        certified.insert("tip".to_owned(), Value::from(pending.deadline_height - 15));
        let bits = opening.reveal.payload.iter().step_by(2);
        certified.insert(
            "controls".to_owned(),
            Value::Array(bits.map(|bits| Value::from(u64::from(*bits))).collect()),
        );
        certified.insert(
            "salt".to_owned(),
            Value::from(hex::encode(opening.reveal.salt.as_ref())),
        );

        let seeds = [16_u64, 17].map(|slot| Value::from(slot ^ 0x80));
        let vectors = Map::from_iter([
            ("base".to_owned(), Value::Object(base.clone())),
            ("inputSeeds".to_owned(), Value::Array(seeds.into())),
            ("cases".to_owned(), Value::Array(cases)),
            ("refund".to_owned(), Value::Object(vector(&refund))),
            ("dnf".to_owned(), Value::Object(vector(&dnf))),
            ("certified".to_owned(), Value::Object(certified)),
        ]);
        let mut text = json::to_string_pretty(&Value::Object(vectors)).unwrap();
        text.push('\n');
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn only_unstartable_lobby_can_expire_and_refund_original_owner() {
        let mut row = started(NativeFinalityFixture::start_pq("stock-dispute").network_id());
        let expire = StockRecoveryV1::Expire(ExpireGameSessionV1 {
            session_id: row.session_id,
        });
        assert!(
            expire
                .validate(&row, row.deadline_height, ms(row.deadline_height + 1))
                .is_err()
        );
        row.phase = GamePhaseV1::Lobby;
        row.participants.pop();
        row.liability = row.stake.clone();
        row.revision = 2;
        row.checkpoint = None;
        row.roster_hash = Hash::new([]);
        row.input_commitments.clear();
        row.input_reveals.clear();
        row.simulation_state.clear();
        row.dispute_root = replay_game_dispute_root_v1(&row);
        assert!(
            expire
                .validate(&row, row.deadline_height - 1, ms(row.deadline_height))
                .is_err()
        );
        let mut refunded = expire
            .successor(&row, block(row.deadline_height + 1), true)
            .unwrap();
        assert!(refunded.liability.is_zero());
        refunded.payout_claims[0].slot = 1;
        assert!(validate_stock_refund_v1(&refunded).is_err());
        let pending = expire
            .successor(&row, block(row.deadline_height + 1), false)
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
