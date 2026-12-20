//! Authenticated paid Stock admission and the initial cooperative race.
use super::*;
use iroha_data_model::{
    game::{
        GameAccessV1, SignedStockCheckpointV1, game_custody_account_v1, game_message_hash_v1,
        replay_game_dispute_root_v1,
    },
    isi::game::{
        CommitStockCheckpointV1, JoinGameSessionV1, OpenGameSessionV1, StartGameSessionV1,
    },
};

/// Validate the exact public paid lobby or initial playing cut. Authentication of
/// the row, network and deployment asset is the caller's separate responsibility.
///
/// # Errors
/// Rejects unsupported rules, other phases, malformed rosters or inconsistent accounting.
pub fn validate_stock_lobby_v1(row: &ReplayGameSessionV1) -> Result<()> {
    let network = row.network_id;
    let playing = row.phase == GamePhaseV1::Playing;
    let count = row.participants.len();
    ensure!(
        row.version == 1
            && row.profile_id == stock_replay_profile_id_v1()
            && row.manifest.profile_id == row.profile_id
            && row.manifest.application_id == stock_application_id_v1()
            && matches!(row.manifest.access, GameAccessV1::Public)
            && row.manifest.payout_policy == GamePayoutPolicyV1::EqualWinnersOrRefund
            && row.manifest_hash
                == game_message_hash_v1(&network, "session-manifest", &row.manifest)
            && !row.stake.is_zero()
            && row.stake.scale() <= row.payout_scale
            && row.payout_scale <= 28
            && row.custody
                == game_custody_account_v1(&network, &row.session_id, &row.asset_definition)
            && row.dispute_root == replay_game_dispute_root_v1(row)
            && count <= usize::from(row.manifest.max_participants)
            && row.revision == 1 + count as u64 + u64::from(playing)
            && (playing || row.phase == GamePhaseV1::Lobby)
            && row.next_tick == 0
            && row.epoch == 0
            && row.deadline_height > 0
            && row.result.is_none()
            && row.verification_id.is_none()
            && row.terminal_at_height.is_none()
            && row.resources.is_empty()
            && row.item_stakes.is_empty()
            && row.payout_claims.is_empty()
            && row.pending_certificate.is_none()
            && row.transcript_anchors.is_empty()
            && row.forced_batches.is_empty(),
        "expected a public funded Stock lobby or initial race"
    );
    execution_proofs::validate_game_manifest_v1(&row.manifest)
        .map_err(|_| eyre!("invalid Stock manifest"))?;
    iroha_data_model::game::GameAdmissionBodyV1::from_replay_session(row)
        .validate_for_manifest(&row.manifest)
        .map_err(|_| eyre!("invalid Stock identities or admission"))?;
    let mut pool = Quantity::zero();
    for p in &row.participants {
        ensure!(
            p.dnf_at_tick.is_none() && p.account != row.custody,
            "invalid Stock entrant"
        );
        execution_proofs::validate_game_participant_v1(&row.manifest, &p.application_data)
            .map_err(|_| eyre!("invalid Stock car"))?;
        pool = pool
            .checked_add(&row.stake)
            .map_err(|_| eyre!("invalid Stock liability"))?;
    }
    ensure!(
        pool == row.liability,
        "Stock entry liability disagrees with roster"
    );
    if playing {
        ensure!(
            row.checkpoint
                .as_ref()
                .is_some_and(|c| c.checkpoint.tick == 0
                    && !c.checkpoint.terminal
                    && c.replay.is_empty()
                    && c.signatures.is_empty()),
            "expected initial Stock checkpoint"
        );
        execution_proofs::validate_retained_stock_history_v1(row)
            .map_err(|_| eyre!("invalid initial Stock state"))?;
    } else {
        ensure!(
            row.checkpoint.is_none()
                && row.roster_hash == Hash::new([])
                && row.input_commitments.is_empty()
                && row.input_reveals.is_empty(),
            "invalid Stock lobby history"
        );
    }
    Ok(())
}

/// Replay a cooperative race from its authenticated initial state. Returns the
/// result only after verifying every ordered gameplay signature.
///
/// # Errors
/// Rejects a nonterminal, partial, inconsistent or unsigned checkpoint.
pub fn stock_checkpoint_result_v1(
    row: &ReplayGameSessionV1,
    signed: &SignedStockCheckpointV1,
) -> Result<iroha_data_model::game::GameOutcomeV1> {
    let next = checkpoint_successor(row, signed)?;
    let (_, outcome) = execution_proofs::derive_stock_settlement_v1(&next)
        .map_err(|_| eyre!("Stock checkpoint did not yield a signed terminal history"))?;
    Ok(outcome)
}

fn checkpoint_successor(
    row: &ReplayGameSessionV1,
    signed: &SignedStockCheckpointV1,
) -> Result<ReplayGameSessionV1> {
    validate_stock_lobby_v1(row)?;
    ensure!(
        row.phase == GamePhaseV1::Playing && signed.checkpoint.terminal,
        "expected a terminal Stock checkpoint"
    );
    execution_proofs::validate_stock_checkpoint_v1(row, signed)
        .map_err(|_| eyre!("invalid Stock replay"))?;
    let mut next = row.clone();
    next.phase = GamePhaseV1::AwaitingProof;
    next.next_tick = signed.checkpoint.tick;
    next.checkpoint = Some(signed.clone());
    next.revision = next
        .revision
        .checked_add(1)
        .ok_or_else(|| eyre!("revision overflow"))?;
    next.dispute_root = replay_game_dispute_root_v1(&next);
    Ok(next)
}

impl VerifiedStockReadV1<'_> {
    pub(super) fn verify_open(
        &self,
        expected: HashOf<TransactionEntrypoint>,
        committed: &CommittedTransaction,
    ) -> Result<()> {
        let open = self.approved_instruction::<OpenGameSessionV1>(expected, committed)?;
        let row = self.session;
        validate_stock_lobby_v1(row)?;
        let height = self.block.height();
        ensure!(
            row.phase == GamePhaseV1::Lobby
                && open.session_id == row.session_id
                && open.manifest == row.manifest
                && open.stake == row.stake
                && open.asset_definition == row.asset_definition
                && open.join_deadline_height == row.deadline_height
                && row.deadline_height > height
                && row.deadline_height - height <= 300,
            "unexpected Stock opening"
        );
        Ok(())
    }

    pub(super) fn verify_entry(
        &self,
        before: &VerifiedStockReadV1<'_>,
        expected: HashOf<TransactionEntrypoint>,
        committed: &CommittedTransaction,
    ) -> Result<()> {
        let old = before.session;
        let row = self.session;
        ensure!(
            self.block.height() > before.block.height()
                && row.network_id == old.network_id
                && row.session_id == old.session_id
                && row.manifest == old.manifest
                && row.stake == old.stake
                && row.asset_definition == old.asset_definition
                && row.payout_scale == old.payout_scale
                && row.custody == old.custody
                && row.participants.starts_with(&old.participants),
            "Stock terms or roster changed"
        );
        if old.phase == GamePhaseV1::Playing {
            let commit =
                self.approved_instruction::<CommitStockCheckpointV1>(expected, committed)?;
            ensure!(
                commit.session_id == row.session_id
                    && commit.frontier.is_none()
                    && self.settlement.is_some()
                    && *row == checkpoint_successor(old, &commit.checkpoint)?,
                "unexpected Stock checkpoint result"
            );
            return Ok(());
        }
        validate_stock_lobby_v1(row)?;
        let height = self.block.height();
        if row.phase == GamePhaseV1::Playing {
            ensure!(
                height.checked_add(300) == Some(row.deadline_height)
                    && (row.participants.len() == usize::from(row.manifest.max_participants)
                        || height > old.deadline_height),
                "unexpected start height"
            );
        } else {
            ensure!(
                old.deadline_height == row.deadline_height,
                "Stock join deadline changed"
            );
        }
        let TransactionEntrypoint::External(tx) = committed.entrypoint() else {
            return Err(eyre!("expected a signed entry"));
        };
        if let Executable::Instructions(list) = tx.instructions()
            && list
                .first()
                .is_some_and(|i| i.as_any().is::<StartGameSessionV1>())
        {
            let start = self.approved_instruction::<StartGameSessionV1>(expected, committed)?;
            ensure!(
                start.session_id == row.session_id && row.phase == GamePhaseV1::Playing,
                "unexpected Stock start"
            );
        } else {
            let join = self.approved_instruction::<JoinGameSessionV1>(expected, committed)?;
            let terms_match = join.expected_manifest_hash == row.manifest_hash
                && join.expected_asset_definition == row.asset_definition
                && join.expected_stake == row.stake;
            ensure!(
                height <= old.deadline_height
                    && join.session_id == row.session_id
                    && terms_match
                    && join.resources.is_empty()
                    && join.invitation.is_none()
                    && row.participants[old.participants.len()..]
                        .iter()
                        .any(|p| &p.account == tx.authority()
                            && p.input_key == join.input_key
                            && p.application_data == join.application_data),
                "unexpected Stock admission"
            );
        }
        Ok(())
    }
}
