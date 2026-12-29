//! Deterministic, state-dependent Stock settlement. The source is always the ledger
//! record selected by the caller's authenticated state, never a proof payload.
use iroha_crypto::{Algorithm, Hash};
use iroha_data_model::{
    NetworkId,
    execution_proofs::{
        ExecutionProofEnvelopeV1, ExecutionProofProfileV1, ExecutionProofRelationV1,
        ExecutionPublicInputsV1, RACE_CONTROL_MASK_V1, RACE_MAX_TICKS_V1, RACE_SKIN_COUNT_V1,
        RaceInputFrameV1, RaceStateV1, RaceTrackV1,
    },
    game::{
        GameAccessV1, GameAdmissionBodyV1, GameCheckpointV1, GameDnfEventV1, GameManifestV1,
        GameOutcomeV1, GamePayoutPolicyV1, GamePhaseV1, GameTranscriptBatchV1, GameTranscriptV1,
        ReplayGameSessionV1, SignedStockCheckpointV1, game_custody_account_v1,
        game_message_hash_v1, game_roster_hash_v1, game_winner_amounts_v1,
        replay_game_dispute_root_v1,
        stock::{
            stock_application_id_v1, stock_checkpoint_message_v1, stock_replay_profile_id_v1,
            stock_source_commitment_v1,
        },
    },
};
use norito::codec::{Decode, Encode};

use super::{
    ExecutionProofErrorV1 as Error, apply_race_dnf_v1, initial_race_state_v1, race_result_v1,
    race_rules_hash_v1, race_state_root_v1, step_race_v1,
};

const BATCH: u32 = 6;
const MAX_BATCHES: usize = (RACE_MAX_TICKS_V1 / BATCH) as usize;

pub(super) fn profile() -> ExecutionProofProfileV1 {
    ExecutionProofProfileV1 {
        version: 1,
        profile_id: stock_replay_profile_id_v1(),
        rules_hash: race_rules_hash_v1(),
        relation: ExecutionProofRelationV1::RaceV1,
        // No probabilistic proof soundness parameter. All transitions are checked.
        target_soundness_bits: 0,
        maximum_proof_bytes: 1024,
        qualified: false,
    }
}

pub(super) fn track(manifest: &GameManifestV1) -> Result<RaceTrackV1, Error> {
    if manifest.version != 1
        || manifest.application_id != stock_application_id_v1()
        || manifest.profile_id != stock_replay_profile_id_v1()
        || manifest.min_participants != 2
        || !(2..=8).contains(&manifest.max_participants)
        || manifest.batch_ticks != 6
        || manifest.max_ticks != RACE_MAX_TICKS_V1
        || manifest.max_input_bytes != 12
        || manifest.max_participant_data_bytes != 1
        || matches!(&manifest.access, GameAccessV1::Invite(key)
            if key.try_algorithm().ok() != Some(Algorithm::MlDsa))
    {
        return Err(Error::Statement);
    }
    let mut input = manifest.application_parameters.as_slice();
    let track = RaceTrackV1::decode(&mut input).map_err(|_| Error::Statement)?;
    if !input.is_empty() || track.encode() != manifest.application_parameters {
        return Err(Error::Statement);
    }
    Ok(track)
}

pub(super) fn participant(manifest: &GameManifestV1, data: &[u8]) -> Result<(), Error> {
    track(manifest)?;
    if !matches!(data, [skin] if *skin < RACE_SKIN_COUNT_V1) {
        return Err(Error::Statement);
    }
    Ok(())
}

pub(super) fn controls(input: &[u8]) -> Result<(), Error> {
    if input.len() != 12
        || input
            .as_chunks::<2>()
            .0
            .iter()
            .any(|word| u16::from_le_bytes(*word) & !RACE_CONTROL_MASK_V1 != 0)
    {
        return Err(Error::Replay);
    }
    Ok(())
}

fn initial(manifest: &GameManifestV1, count: u8) -> Result<RaceStateV1, Error> {
    if !(2..=manifest.max_participants).contains(&count) {
        return Err(Error::Replay);
    }
    initial_race_state_v1(track(manifest)?, count).map_err(|_| Error::Replay)
}

pub(super) fn genesis(
    network: &NetworkId,
    manifest: &GameManifestV1,
    count: u8,
) -> Result<Hash, Error> {
    Ok(race_state_root_v1(network, &initial(manifest, count)?))
}

fn validate_source(session: &ReplayGameSessionV1) -> Result<RaceStateV1, Error> {
    let count = session.participants.len();
    let state = initial(
        &session.manifest,
        u8::try_from(count).map_err(|_| Error::History)?,
    )?;
    if session.version != 1
        || session.profile_id != session.manifest.profile_id
        || session.revision == 0
        || session.next_tick > RACE_MAX_TICKS_V1
        || !session.next_tick.is_multiple_of(BATCH)
        || session.forced_batches.len() > MAX_BATCHES
        || session.epoch != session.forced_batches.len() as u64
        || session.transcript_anchors.len() > count
        || session.input_commitments.len() != count
        || session.input_reveals.len() != count
        || !session.item_stakes.is_empty()
        || !session.resources.is_empty()
        || (session.phase != GamePhaseV1::Settled
            && (!session.payout_claims.is_empty()
                || session.terminal_at_height.is_some()
                || session.result.is_some()
                || session.verification_id.is_some()))
        || session.manifest_hash
            != game_message_hash_v1(&session.network_id, "session-manifest", &session.manifest)
        || session.custody
            != game_custody_account_v1(
                &session.network_id,
                &session.session_id,
                &session.asset_definition,
            )
        || session.dispute_root != replay_game_dispute_root_v1(session)
    {
        return Err(Error::History);
    }
    let admission = GameAdmissionBodyV1::from_replay_session(session);
    admission
        .validate_for_manifest(&session.manifest)
        .map_err(|_| Error::History)?;
    if session.roster_hash
        != game_roster_hash_v1(&session.network_id, &session.session_id, &admission)
    {
        return Err(Error::History);
    }
    let mut total = session.stake.clone();
    for (slot, player) in session.participants.iter().enumerate() {
        participant(&session.manifest, &player.application_data)?;
        if slot > 0 {
            total = total
                .checked_add(&session.stake)
                .map_err(|_| Error::History)?;
        }
        if let Some(input) = &session.input_reveals[slot] {
            controls(input)?;
            if !matches!(
                session.phase,
                GamePhaseV1::ForcedReveal | GamePhaseV1::Settled
            ) || session.input_commitments[slot].is_none()
            {
                return Err(Error::History);
            }
        }
        if session.input_commitments[slot].is_some()
            && (!matches!(
                session.phase,
                GamePhaseV1::ForcedCommit | GamePhaseV1::ForcedReveal | GamePhaseV1::Settled
            ) || player.dnf_at_tick.is_some())
        {
            return Err(Error::History);
        }
    }
    if (session.phase != GamePhaseV1::Settled && total != session.liability)
        || (session.manifest.payout_policy == GamePayoutPolicyV1::NoPayout && !total.is_zero())
        || (total.is_zero() && session.payout_scale != 0)
        || session.stake.scale() > session.payout_scale
    {
        return Err(Error::History);
    }
    game_winner_amounts_v1(&total, 1, session.payout_scale).map_err(|_| Error::History)?;
    Ok(state)
}

// `removals` also counts a driver who stopped answering after its car finished.
// That car keeps its result, but it cannot keep the remaining race open.
fn terminal(state: &RaceStateV1, removals: &[Option<u32>]) -> bool {
    state.tick == RACE_MAX_TICKS_V1
        || (state.tick.is_multiple_of(BATCH)
            && (state
                .cars
                .iter()
                .all(|car| car.finish_tick.is_some() || car.dnf_tick.is_some())
                || removals.iter().filter(|at| at.is_none()).count() < 2))
}

/// Remove the drivers who missed a deadline before the batch at `tick`.
fn remove_drivers(
    state: &mut RaceStateV1,
    removals: &mut [Option<u32>],
    tick: u32,
    slots: &[u8],
) -> Result<(), Error> {
    let racing = !terminal(state, removals);
    for &slot in slots {
        let at = removals.get_mut(usize::from(slot)).ok_or(Error::History)?;
        if at.replace(tick).is_some() {
            return Err(Error::History);
        }
    }
    let mut retired = slots.to_vec();
    retired.retain(|slot| state.cars[usize::from(*slot)].finish_tick.is_none());
    if racing && !retired.is_empty() {
        apply_race_dnf_v1(state, &retired).map_err(|_| Error::Replay)?;
    }
    Ok(())
}

/// Drive one batch of checked controls. The first terminal state never changes.
fn drive_batch(
    state: &mut RaceStateV1,
    removals: &[Option<u32>],
    inputs: &[Vec<u8>],
    frame: &mut RaceInputFrameV1,
) -> Result<(), Error> {
    if terminal(state, removals) {
        return Ok(());
    }
    for word in 0..BATCH as usize {
        frame.tick = state.tick;
        frame.controls.clear();
        frame.controls.extend(
            inputs
                .iter()
                .map(|input| input.get(2 * word).copied().map_or(0, u16::from)),
        );
        step_race_v1(state, frame).map_err(|_| Error::Replay)?;
    }
    Ok(())
}

fn verify_signers(
    session: &ReplayGameSessionV1,
    signed: &SignedStockCheckpointV1,
) -> Result<(), Error> {
    if signed.checkpoint.tick == 0 {
        return if signed.signatures.is_empty() {
            Ok(())
        } else {
            Err(Error::History)
        };
    }
    if signed.signatures.len() != session.participants.len() {
        return Err(Error::History);
    }
    let message = stock_checkpoint_message_v1(session, signed);
    for (slot, (sig, player)) in signed
        .signatures
        .iter()
        .zip(&session.participants)
        .enumerate()
    {
        if usize::from(sig.slot) != slot
            || sig.signature.payload().len() != Algorithm::MlDsa.signature_payload_len()
            || sig.signature.verify(&player.input_key, &message).is_err()
        {
            return Err(Error::History);
        }
    }
    Ok(())
}

fn transcript_root(session: &ReplayGameSessionV1, transcript: &GameTranscriptV1) -> Hash {
    game_message_hash_v1(&session.network_id, "input-transcript", transcript)
}

struct Replay {
    checkpoint: GameCheckpointV1,
    state: RaceStateV1,
    terminal: bool,
    transcript_root: Hash,
}

// A checkpoint covers [0, checkpoint_tick). A forced DNF at its right edge
// therefore changes eligibility *after* validating that checkpoint and anchor.
// It never changes a terminal race or a car that already finished. Otherwise a
// losing driver could wait for the winner to leave and collect the pool.
fn replay(session: &ReplayGameSessionV1, prefix: &[u8], through: u32) -> Result<Replay, Error> {
    let mut state = validate_source(session)?;
    let count = session.participants.len();
    let width = count * BATCH as usize;
    if through > RACE_MAX_TICKS_V1
        || !through.is_multiple_of(BATCH)
        || prefix.len() > through as usize * count
        || !prefix.len().is_multiple_of(width)
    {
        return Err(Error::History);
    }
    let checkpoint_tick = (prefix.len() / count) as u32;
    let mut transcript = GameTranscriptV1 {
        batches: Vec::new(),
        dnf_events: Vec::new(),
    };
    let mut forced = session.forced_batches.iter().peekable();
    let mut anchors = session.transcript_anchors.iter().peekable();
    let mut checkpoint = None;
    let mut epoch = 0;
    let mut removals = vec![None; count];
    let mut last_anchor = None;
    let mut frame = RaceInputFrameV1 {
        tick: 0,
        controls: Vec::with_capacity(count),
    };
    for tick in (0..=through).step_by(BATCH as usize) {
        if tick == checkpoint_tick {
            if state.tick != tick {
                return Err(Error::History);
            }
            checkpoint = Some(GameCheckpointV1 {
                session_id: session.session_id,
                epoch,
                tick,
                transcript_root: transcript_root(session, &transcript),
                state_root: race_state_root_v1(&session.network_id, &state),
                terminal: terminal(&state, &removals),
            });
        }
        if let Some(anchor) = anchors.next_if(|a| a.tick == tick) {
            if tick > checkpoint_tick
                || anchor.transcript_root != transcript_root(session, &transcript)
            {
                return Err(Error::History);
            }
            last_anchor = Some(tick);
        }
        if tick == through {
            break;
        }
        let batch = forced.next_if(|b| b.start_tick == tick);
        if let Some(batch) = batch {
            if batch.epoch != epoch
                || batch.inputs.len() != count
                || batch.dnf_slots.windows(2).any(|pair| pair[0] >= pair[1])
            {
                return Err(Error::History);
            }
            epoch += 1;
            if !batch.dnf_slots.is_empty() {
                if last_anchor.is_none() {
                    return Err(Error::History);
                }
                remove_drivers(&mut state, &mut removals, tick, &batch.dnf_slots)?;
                transcript.dnf_events.push(GameDnfEventV1 {
                    tick,
                    slots: batch.dnf_slots.clone(),
                });
            }
        } else if tick >= checkpoint_tick {
            return Err(Error::History);
        }
        let mut inputs = Vec::with_capacity(count);
        for (slot, removed) in removals.iter().enumerate() {
            let retained = batch.map(|b| b.inputs[slot].as_slice());
            let input = if tick < checkpoint_tick {
                let start = tick as usize * count;
                let mut words = Vec::with_capacity(12);
                for row in prefix[start..start + width].chunks_exact(count) {
                    if removed.is_some() {
                        if row[slot] != 0 {
                            return Err(Error::Replay);
                        }
                    } else {
                        words.extend(u16::from(row[slot]).to_le_bytes());
                    }
                }
                if retained.is_some_and(|old| old != words) {
                    return Err(Error::History);
                }
                words
            } else {
                retained.ok_or(Error::History)?.to_vec()
            };
            if removed.is_some() {
                if !input.is_empty() {
                    return Err(Error::History);
                }
            } else {
                controls(&input)?;
            }
            inputs.push(input);
        }
        // Keep checking every later batch, including forced removals, but never
        // mutate the first terminal state or advance physics beyond it.
        drive_batch(&mut state, &removals, &inputs, &mut frame)?;
        transcript.batches.push(GameTranscriptBatchV1 {
            start_tick: tick,
            inputs,
        });
    }
    if forced.next().is_some()
        || anchors.next().is_some()
        || epoch != session.epoch
        || removals
            .iter()
            .zip(&session.participants)
            .any(|(at, p)| *at != p.dnf_at_tick)
    {
        return Err(Error::History);
    }
    let checkpoint = checkpoint.ok_or(Error::History)?;
    Ok(Replay {
        terminal: terminal(&state, &removals),
        state,
        // A checkpoint at the end of the history already names this transcript.
        transcript_root: if checkpoint.tick == through {
            checkpoint.transcript_root
        } else {
            transcript_root(session, &transcript)
        },
        checkpoint,
    })
}

/// Prepare the exact checkpoint for a public tick-major input prefix, before signing.
///
/// # Errors
/// Rejects prefix rewrites, gaps, noncanonical controls and histories ending after termination.
pub fn derive_stock_checkpoint_v1(
    session: &ReplayGameSessionV1,
    prefix: &[u8],
) -> Result<GameCheckpointV1, Error> {
    Ok(replay_checkpoint(session, prefix)?.checkpoint)
}

fn replay_checkpoint(session: &ReplayGameSessionV1, prefix: &[u8]) -> Result<Replay, Error> {
    let old = session.checkpoint.as_ref().ok_or(Error::History)?;
    let count = session.participants.len();
    if !matches!(
        session.phase,
        GamePhaseV1::Playing
            | GamePhaseV1::SelectingCheckpoint
            | GamePhaseV1::ForcedCommit
            | GamePhaseV1::ForcedReveal
    ) || !(2..=8).contains(&count)
        || prefix.len() > count * RACE_MAX_TICKS_V1 as usize
        || prefix.is_empty()
        || !prefix.starts_with(&old.replay)
        || old.checkpoint.tick > session.next_tick
        || old.replay.len() != old.checkpoint.tick as usize * count
        || old.checkpoint.terminal
    {
        return Err(Error::History);
    }
    let tick = (prefix.len() / count) as u32;
    // Only a later history signed by every driver can supersede certified controls.
    if tick < session.next_tick
        || session
            .pending_certificate
            .as_ref()
            .is_some_and(|frontier| tick <= frontier.start_tick)
    {
        return Err(Error::History);
    }
    let result = replay(session, prefix, tick)?;
    if result.checkpoint.epoch != session.epoch {
        return Err(Error::History);
    }
    Ok(result)
}

/// Validate the data behind a proposed checkpoint. The ledger separately verifies
/// every gameplay signature before installing the certificate.
///
/// # Errors
/// Rejects any mismatch with the state and history reproduced from the proposed prefix.
pub fn validate_stock_checkpoint_v1(
    session: &ReplayGameSessionV1,
    signed: &SignedStockCheckpointV1,
) -> Result<(), Error> {
    accept_stock_checkpoint_v1(session, signed).map(drop)
}

/// Validate a proposed checkpoint and return the race state at its tick.
///
/// The ledger stores that state with the certificate, so the race is replayed
/// once when the certificate arrives and not again when it settles. The caller
/// separately verifies every gameplay signature.
///
/// # Errors
/// Rejects any mismatch with the state and history reproduced from the proposed prefix.
pub fn accept_stock_checkpoint_v1(
    session: &ReplayGameSessionV1,
    signed: &SignedStockCheckpointV1,
) -> Result<Vec<u8>, Error> {
    let checked = replay_checkpoint(session, &signed.replay)?;
    if signed.checkpoint != checked.checkpoint {
        return Err(Error::History);
    }
    Ok(checked.state.encode())
}

/// Race state of a started session before its first tick.
///
/// # Errors
/// Rejects an unsupported manifest or driver count.
pub fn initial_stock_state_v1(manifest: &GameManifestV1, count: u8) -> Result<Vec<u8>, Error> {
    Ok(initial(manifest, count)?.encode())
}

fn retained_state(session: &ReplayGameSessionV1) -> Result<RaceStateV1, Error> {
    let mut bytes = session.simulation_state.as_slice();
    let state = RaceStateV1::decode(&mut bytes).map_err(|_| Error::History)?;
    if !bytes.is_empty()
        || state.encode() != session.simulation_state
        || state.track != track(&session.manifest)?
        || state.cars.len() != session.participants.len()
        || state.tick > session.next_tick
    {
        return Err(Error::History);
    }
    Ok(state)
}

fn removal_ticks(session: &ReplayGameSessionV1) -> Vec<Option<u32>> {
    session
        .participants
        .iter()
        .map(|player| player.dnf_at_tick)
        .collect()
}

/// Apply the newest forced batch to the retained race state. Call it after the
/// batch, its removals and the next tick are in the session. Returns whether the
/// race is over.
///
/// # Errors
/// Rejects a batch that does not extend the retained state.
pub fn advance_stock_state_v1(session: &mut ReplayGameSessionV1) -> Result<bool, Error> {
    let mut state = retained_state(session)?;
    let batch = session.forced_batches.last().ok_or(Error::History)?;
    let mut removals = removal_ticks(session);
    for &slot in &batch.dnf_slots {
        let at = removals.get_mut(usize::from(slot)).ok_or(Error::History)?;
        if at.take() != Some(batch.start_tick) {
            return Err(Error::History);
        }
    }
    if terminal(&state, &removals)
        || state.tick != batch.start_tick
        || batch.start_tick.checked_add(BATCH) != Some(session.next_tick)
        || batch.inputs.len() != state.cars.len()
    {
        return Err(Error::History);
    }
    if !batch.dnf_slots.is_empty() {
        remove_drivers(
            &mut state,
            &mut removals,
            batch.start_tick,
            &batch.dnf_slots,
        )?;
    }
    for (input, removed) in batch.inputs.iter().zip(&removals) {
        if removed.is_none() {
            controls(input)?;
        } else if !input.is_empty() {
            return Err(Error::History);
        }
    }
    let mut frame = RaceInputFrameV1 {
        tick: state.tick,
        controls: Vec::with_capacity(state.cars.len()),
    };
    drive_batch(&mut state, &removals, &batch.inputs, &mut frame)?;
    let over = terminal(&state, &removals);
    session.simulation_state = state.encode();
    Ok(over)
}

fn retained_history(session: &ReplayGameSessionV1) -> Result<Replay, Error> {
    let signed = session.checkpoint.as_ref().ok_or(Error::History)?;
    if (signed.checkpoint.terminal && session.next_tick != signed.checkpoint.tick)
        || matches!(session.phase, GamePhaseV1::Lobby | GamePhaseV1::Cancelled)
    {
        return Err(Error::History);
    }
    let checked = replay(session, &signed.replay, session.next_tick)?;
    if checked.checkpoint != signed.checkpoint || checked.state.encode() != session.simulation_state
    {
        return Err(Error::History);
    }
    verify_signers(session, signed)?;
    Ok(checked)
}

fn outcome(state: &RaceStateV1, terminal: bool) -> Result<GameOutcomeV1, Error> {
    if !terminal {
        return Err(Error::History);
    }
    let result = race_result_v1(state).map_err(|_| Error::Replay)?;
    Ok(GameOutcomeV1 {
        terminal_tick: state.tick,
        winner_slots: result.winners.clone(),
        result: result.encode(),
    })
}

fn statement(
    session: &ReplayGameSessionV1,
    transcript_root: Hash,
    outcome: &GameOutcomeV1,
) -> ExecutionPublicInputsV1 {
    ExecutionPublicInputsV1 {
        network_id: session.network_id,
        session_id: session.session_id,
        manifest_hash: session.manifest_hash,
        roster_hash: session.roster_hash,
        transcript_root,
        dispute_root: session.dispute_root,
        outcome_hash: game_message_hash_v1(&session.network_id, "session-outcome", outcome),
    }
}

fn verification_id(session: &ReplayGameSessionV1, statement: &ExecutionPublicInputsV1) -> Hash {
    let digest = game_message_hash_v1(&session.network_id, "execution-statement", statement);
    game_message_hash_v1(
        &session.network_id,
        "execution-proof-verification",
        &(session.profile_id, digest),
    )
}

fn validate_settled(session: &ReplayGameSessionV1, replay: &Replay) -> Result<(), Error> {
    let expected = outcome(&replay.state, replay.terminal)?;
    let statement = statement(session, replay.transcript_root, &expected);
    if session.result.as_ref() != Some(&expected)
        || session.pending_certificate.is_some()
        || session.terminal_at_height.is_none_or(|height| height == 0)
        || session.verification_id != Some(verification_id(session, &statement))
    {
        return Err(Error::History);
    }
    let n = session.participants.len();
    let mut pool = session.stake.clone();
    for _ in 1..n {
        pool = pool
            .checked_add(&session.stake)
            .map_err(|_| Error::History)?;
    }
    let mut outstanding = pool.checked_sub(&pool).map_err(|_| Error::History)?;
    let (slots, amounts) = if expected.winner_slots.is_empty() {
        (
            (0..n as u8).collect::<Vec<_>>(),
            vec![session.stake.clone(); n],
        )
    } else {
        let amounts =
            game_winner_amounts_v1(&pool, expected.winner_slots.len(), session.payout_scale)
                .map_err(|_| Error::History)?;
        (expected.winner_slots, amounts)
    };
    let mut claims = session.payout_claims.iter();
    for (slot, amount) in slots.into_iter().zip(amounts) {
        if amount.is_zero() {
            continue;
        }
        let claim = claims.next().ok_or(Error::History)?;
        if claim.slot != slot || claim.amount != amount || claim.remaining > amount {
            return Err(Error::History);
        }
        outstanding = outstanding
            .checked_add(&claim.remaining)
            .map_err(|_| Error::History)?;
    }
    if claims.next().is_some() || outstanding != session.liability {
        return Err(Error::History);
    }
    Ok(())
}

/// Recheck an installed genesis or signed history during recovery. The caller
/// separately validates in-flight commitment certificates and custody balances.
///
/// # Errors
/// Rejects a malformed retained certificate, transcript, or finalized outcome.
pub fn validate_retained_stock_history_v1(session: &ReplayGameSessionV1) -> Result<(), Error> {
    let checked = retained_history(session)?;
    if session.phase == GamePhaseV1::Settled {
        return validate_settled(session, &checked);
    }
    if session.phase == GamePhaseV1::AwaitingProof && !checked.terminal {
        return Err(Error::History);
    }
    Ok(())
}

/// Construct a settlement using exclusively the selected public ledger record.
/// No player secret, prover, administrator, or relayer identity is needed.
///
/// # Errors
/// Rejects unsealed, nonterminal, stale, inconsistent or unauthenticated histories.
pub fn derive_stock_settlement_v1(
    session: &ReplayGameSessionV1,
) -> Result<(ExecutionProofEnvelopeV1, GameOutcomeV1), Error> {
    if !matches!(
        session.phase,
        GamePhaseV1::AwaitingProof | GamePhaseV1::ForcedCommit | GamePhaseV1::ForcedReveal
    ) || session.pending_certificate.is_some()
    {
        return Err(Error::History);
    }
    let checked = retained_history(session)?;
    let outcome = outcome(&checked.state, checked.terminal)?;
    let proof = ExecutionProofEnvelopeV1 {
        version: 1,
        profile_id: session.profile_id,
        statement: statement(session, checked.transcript_root, &outcome),
        proof_bytes: stock_source_commitment_v1(session).to_vec(),
    };
    Ok((proof, outcome))
}

/// Complete input transcript of the retained history, without driving the race.
fn retained_transcript(session: &ReplayGameSessionV1) -> Result<GameTranscriptV1, Error> {
    let signed = session.checkpoint.as_ref().ok_or(Error::History)?;
    let count = session.participants.len();
    let through = signed.checkpoint.tick;
    if signed.replay.len() != through as usize * count {
        return Err(Error::History);
    }
    let mut transcript = GameTranscriptV1 {
        batches: Vec::with_capacity((session.next_tick / BATCH) as usize),
        dnf_events: Vec::new(),
    };
    let removals = removal_ticks(session);
    for (index, rows) in signed
        .replay
        .chunks_exact(count * BATCH as usize)
        .enumerate()
    {
        let start_tick = index as u32 * BATCH;
        transcript.batches.push(GameTranscriptBatchV1 {
            start_tick,
            inputs: (0..count)
                .map(|slot| {
                    if removals[slot].is_some_and(|at| at <= start_tick) {
                        return Vec::new();
                    }
                    rows.iter()
                        .skip(slot)
                        .step_by(count)
                        .flat_map(|control| u16::from(*control).to_le_bytes())
                        .collect()
                })
                .collect(),
        });
    }
    for batch in &session.forced_batches {
        if !batch.dnf_slots.is_empty() {
            transcript.dnf_events.push(GameDnfEventV1 {
                tick: batch.start_tick,
                slots: batch.dnf_slots.clone(),
            });
        }
        if batch.start_tick >= through {
            transcript.batches.push(GameTranscriptBatchV1 {
                start_tick: batch.start_tick,
                inputs: batch.inputs.clone(),
            });
        }
    }
    Ok(transcript)
}

/// Settle from the race state that the ledger already computed.
///
/// Every accepted checkpoint and forced batch was replayed when it arrived, and
/// the certificate's signatures were verified then. This check therefore repeats
/// neither. Its work is bounded by the size of the retained record. Recovery, the
/// wallet and every other reader outside consensus must keep using
/// [`verify_stock_settlement_v1`], which replays the complete race.
///
/// # Errors
/// Rejects unsealed or nonterminal sessions, wrong statements and wrong results.
pub fn settle_stock_v1(
    session: &ReplayGameSessionV1,
    proof: &ExecutionProofEnvelopeV1,
    result: &GameOutcomeV1,
) -> Result<(), Error> {
    if session.phase != GamePhaseV1::AwaitingProof || session.pending_certificate.is_some() {
        return Err(Error::History);
    }
    validate_envelope(proof)?;
    let state = retained_state(session)?;
    let expected = outcome(&state, terminal(&state, &removal_ticks(session)))?;
    // Compare the declared result first. The fee follows its length and drivers,
    // and the hashes below are the only work that grows with them.
    if result != &expected {
        return Err(Error::Statement);
    }
    let transcript = if session.forced_batches.is_empty() {
        let signed = session.checkpoint.as_ref().ok_or(Error::History)?;
        signed.checkpoint.transcript_root
    } else {
        transcript_root(session, &retained_transcript(session)?)
    };
    if proof.statement != statement(session, transcript, &expected)
        || proof.proof_bytes != stock_source_commitment_v1(session)
    {
        return Err(Error::Statement);
    }
    Ok(())
}

fn validate_envelope(proof: &ExecutionProofEnvelopeV1) -> Result<(), Error> {
    if proof.version != 1
        || proof.profile_id != stock_replay_profile_id_v1()
        || proof.proof_bytes.len() != 52
        || !proof.proof_bytes.starts_with(b"SCP1")
        || proof.encode().len() > profile().maximum_proof_bytes as usize
    {
        return Err(Error::Envelope);
    }
    Ok(())
}

/// Recompute the public statement and every result byte from current ledger state.
///
/// # Errors
/// Rejects unsupported wire formats, source substitutions, wrong statements and wrong results.
pub fn verify_stock_settlement_v1(
    session: &ReplayGameSessionV1,
    proof: &ExecutionProofEnvelopeV1,
    outcome: &GameOutcomeV1,
) -> Result<(), Error> {
    validate_envelope(proof)?;
    let (expected, result) = derive_stock_settlement_v1(session)?;
    if proof != &expected || outcome != &result {
        return Err(Error::Statement);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use iroha_crypto::{HashOf, KeyPair, Signature};
    use iroha_data_model::{
        account::AccountId,
        asset::AssetDefinitionId,
        block::BlockHeader,
        game::{GameForcedBatchV1, GameParticipantV1, GameSlotSignatureV1, GameTranscriptAnchorV1},
    };
    use iroha_model_base::domain::DomainId;

    fn key(seed: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![seed ^ 0x80; 32], Algorithm::MlDsa).unwrap()
    }

    fn refresh(session: &mut ReplayGameSessionV1) {
        session.dispute_root = replay_game_dispute_root_v1(session);
        session.revision += 1;
    }

    fn fixture(track: RaceTrackV1, count: u8) -> ReplayGameSessionV1 {
        let network_id = NetworkId::from_genesis_hash(
            HashOf::<BlockHeader>::from_untyped_unchecked(Hash::prehashed([0x41; 32])),
        );
        let session_id = Hash::new(b"SC-PQ-session");
        let asset_definition = AssetDefinitionId::derive_from_components(
            DomainId::try_new("session", "universal").unwrap(),
            "xor".parse().unwrap(),
        );
        let profile_id = stock_replay_profile_id_v1();
        let manifest = GameManifestV1 {
            version: 1,
            application_id: stock_application_id_v1(),
            profile_id,
            application_parameters: track.encode(),
            min_participants: 2,
            max_participants: count,
            batch_ticks: 6,
            max_ticks: RACE_MAX_TICKS_V1,
            max_input_bytes: 12,
            max_participant_data_bytes: 1,
            access: GameAccessV1::Public,
            payout_policy: GamePayoutPolicyV1::NoPayout,
        };
        let checkpoint = GameCheckpointV1 {
            session_id,
            tick: 0,
            epoch: 0,
            terminal: false,
            transcript_root: game_message_hash_v1(
                &network_id,
                "input-transcript",
                &GameTranscriptV1 {
                    batches: Vec::new(),
                    dnf_events: Vec::new(),
                },
            ),
            state_root: genesis(&network_id, &manifest, count).unwrap(),
        };
        let mut session = ReplayGameSessionV1 {
            version: 1,
            network_id,
            session_id,
            profile_id,
            manifest_hash: game_message_hash_v1(&network_id, "session-manifest", &manifest),
            manifest,
            custody: game_custody_account_v1(&network_id, &session_id, &asset_definition),
            asset_definition,
            stake: 0_u32.into(),
            payout_scale: 0,
            liability: 0_u32.into(),
            payout_claims: Vec::new(),
            item_stakes: Vec::new(),
            resources: Vec::new(),
            participants: (0..count)
                .map(|slot| GameParticipantV1 {
                    account: AccountId::new(key(slot + 32).public_key().clone()),
                    input_key: key(slot).public_key().clone(),
                    application_data: vec![slot % 6],
                    dnf_at_tick: None,
                })
                .collect(),
            roster_hash: Hash::new([]),
            phase: GamePhaseV1::Playing,
            revision: 0,
            epoch: 0,
            deadline_height: 300,
            deadline_ms: 0,
            simulation_state: Vec::new(),
            checkpoint: Some(SignedStockCheckpointV1 {
                checkpoint,
                signatures: Vec::new(),
                replay: Vec::new(),
            }),
            pending_certificate: None,
            next_tick: 0,
            input_commitments: vec![None; usize::from(count)],
            input_reveals: vec![None; usize::from(count)],
            transcript_anchors: Vec::new(),
            forced_batches: Vec::new(),
            dispute_root: Hash::new([]),
            verification_id: None,
            terminal_at_height: None,
            result: None,
        };
        session.roster_hash = game_roster_hash_v1(
            &network_id,
            &session_id,
            &GameAdmissionBodyV1::from_replay_session(&session),
        );
        session.simulation_state = initial_stock_state_v1(&session.manifest, count).unwrap();
        refresh(&mut session);
        session
    }

    /// Settle from the retained state and by a full replay. Both must agree.
    fn settle_both(session: &ReplayGameSessionV1) -> (ExecutionProofEnvelopeV1, GameOutcomeV1) {
        let (proof, outcome) = derive_stock_settlement_v1(session).unwrap();
        verify_stock_settlement_v1(session, &proof, &outcome).unwrap();
        settle_stock_v1(session, &proof, &outcome).unwrap();
        (proof, outcome)
    }

    fn sign(session: &ReplayGameSessionV1, replay: Vec<u8>) -> SignedStockCheckpointV1 {
        let mut signed = SignedStockCheckpointV1 {
            checkpoint: derive_stock_checkpoint_v1(session, &replay).unwrap(),
            signatures: Vec::new(),
            replay,
        };
        let message = stock_checkpoint_message_v1(session, &signed);
        for slot in 0..session.participants.len() as u8 {
            signed.signatures.push(GameSlotSignatureV1 {
                slot,
                signature: Signature::new(key(slot).private_key(), &message),
            });
        }
        signed
    }

    fn publish(session: &mut ReplayGameSessionV1, replay: Vec<u8>) {
        let signed = sign(session, replay);
        let checkpoint = signed.checkpoint;
        validate_stock_checkpoint_v1(session, &signed).unwrap();
        session.simulation_state = accept_stock_checkpoint_v1(session, &signed).unwrap();
        session.checkpoint = Some(signed);
        session.next_tick = checkpoint.tick;
        if checkpoint.terminal {
            session.phase = GamePhaseV1::AwaitingProof;
        }
        refresh(session);
        validate_retained_stock_history_v1(session).unwrap();
    }

    fn force(session: &mut ReplayGameSessionV1, dnf: &[u8]) {
        if !dnf.is_empty() {
            let cp = session.checkpoint.as_ref().unwrap().checkpoint;
            let anchor = GameTranscriptAnchorV1 {
                tick: cp.tick,
                transcript_root: cp.transcript_root,
            };
            if session.transcript_anchors.last() != Some(&anchor) {
                session.transcript_anchors.push(anchor);
            }
        }
        for &slot in dnf {
            session.participants[usize::from(slot)].dnf_at_tick = Some(session.next_tick);
        }
        let inputs = session
            .participants
            .iter()
            .map(|p| {
                if p.dnf_at_tick.is_some() {
                    Vec::new()
                } else {
                    vec![0; 12]
                }
            })
            .collect();
        session.forced_batches.push(GameForcedBatchV1 {
            epoch: session.epoch,
            start_tick: session.next_tick,
            inputs,
            dnf_slots: dnf.to_vec(),
        });
        session.epoch += 1;
        session.next_tick += BATCH;
        // The ledger never adds a batch to a finished race. The full replay still
        // accepts such a record, so these tests keep building them.
        let over =
            session.phase == GamePhaseV1::AwaitingProof || advance_stock_state_v1(session).unwrap();
        session.phase = if over {
            GamePhaseV1::AwaitingProof
        } else {
            GamePhaseV1::ForcedCommit
        };
        refresh(session);
    }

    /// Replace the controls of the newest batch, then drive it from the state before it.
    fn redrive(session: &mut ReplayGameSessionV1, before: &ReplayGameSessionV1) {
        session
            .simulation_state
            .clone_from(&before.simulation_state);
        session.phase = if advance_stock_state_v1(session).unwrap() {
            GamePhaseV1::AwaitingProof
        } else {
            GamePhaseV1::ForcedCommit
        };
        refresh(session);
    }

    #[test]
    fn forced_genesis_needs_no_cooperator_or_private_evidence() {
        let mut session = fixture(RaceTrackV1::NeonTokyo, 2);
        validate_retained_stock_history_v1(&session).unwrap();
        assert!(derive_stock_settlement_v1(&session).is_err());
        force(&mut session, &[1]);
        let (proof, outcome) = derive_stock_settlement_v1(&session).unwrap();
        assert_eq!(outcome.terminal_tick, 0);
        assert_eq!(outcome.winner_slots, [0]);
        assert_eq!(proof.proof_bytes.len(), 52);
        assert_eq!(&proof.proof_bytes[..4], b"SCP1");
        assert!(super::super::verify_execution_proof_v1(&proof).is_err());
        settle_both(&session);
        let canonical = session.encode();
        assert_eq!(
            ReplayGameSessionV1::decode(&mut &canonical[..]).unwrap(),
            session
        );
        let mut bad = proof.clone();
        bad.proof_bytes.push(0);
        assert!(verify_stock_settlement_v1(&session, &bad, &outcome).is_err());
        bad = proof.clone();
        bad.statement.transcript_root = Hash::new(b"substitute");
        assert!(verify_stock_settlement_v1(&session, &bad, &outcome).is_err());
        let mut wrong = outcome.clone();
        wrong.winner_slots = vec![1];
        assert!(verify_stock_settlement_v1(&session, &proof, &wrong).is_err());
        session.revision += 1;
        assert!(verify_stock_settlement_v1(&session, &proof, &outcome).is_err());
        session.checkpoint.as_mut().unwrap().checkpoint.state_root = Hash::new([]);
        refresh(&mut session);
        assert!(derive_stock_settlement_v1(&session).is_err());
    }

    #[test]
    fn all_signers_must_authenticate_the_exact_certified_prefix() {
        let mut session = fixture(RaceTrackV1::NeonTokyo, 2);
        publish(&mut session, vec![1; 12]);
        assert!(derive_stock_checkpoint_v1(&session, &[0; 24]).is_err());
        assert!(derive_stock_checkpoint_v1(&session, &[1; 13]).is_err());
        let mut reserved = vec![1; 24];
        reserved[16] = 64;
        assert!(derive_stock_checkpoint_v1(&session, &reserved).is_err());
        force(&mut session, &[0, 1]);
        let (proof, result) = derive_stock_settlement_v1(&session).unwrap();
        assert!(result.winner_slots.is_empty());
        assert_eq!(result.terminal_tick, 6);
        verify_stock_settlement_v1(&session, &proof, &result).unwrap();
        for mutation in 0..8 {
            let mut other = session.clone();
            let cp = other.checkpoint.as_mut().unwrap();
            match mutation {
                0 => {
                    cp.signatures.pop();
                }
                1 => {
                    cp.signatures[0].signature = cp.signatures[1].signature.clone();
                }
                2 => {
                    cp.replay[0] ^= 1;
                }
                3 => {
                    cp.checkpoint.epoch += 1;
                }
                4 => {
                    other.transcript_anchors.clear();
                }
                5 => {
                    other.participants[0].dnf_at_tick = None;
                }
                6 => {
                    other.simulation_state = initial_stock_state_v1(&other.manifest, 2).unwrap();
                }
                _ => {
                    other.forced_batches[0].inputs[0] = vec![0; 12];
                }
            }
            refresh(&mut other);
            assert!(
                derive_stock_settlement_v1(&other).is_err(),
                "mutation {mutation}"
            );
        }
    }

    #[test]
    fn resumed_history_keeps_forced_controls_and_removals() {
        let mut session = fixture(RaceTrackV1::NeonTokyo, 3);
        force(&mut session, &[0]);
        let mut wrong = vec![0; 18];
        wrong[1] = 1;
        assert!(derive_stock_checkpoint_v1(&session, &wrong).is_err());
        wrong[1] = 0;
        wrong[0] = 1;
        assert!(derive_stock_checkpoint_v1(&session, &wrong).is_err());
        publish(&mut session, vec![0; 18]);
        force(&mut session, &[2]);
        let (_, result) = derive_stock_settlement_v1(&session).unwrap();
        assert_eq!(result.winner_slots, [1]);
        assert_eq!(result.terminal_tick, 6);
        session.forced_batches[0].inputs[2][0] = 1;
        refresh(&mut session);
        assert!(derive_stock_settlement_v1(&session).is_err());
    }

    #[test]
    fn maximum_checkpoint_can_settle_without_more_driver_signatures() {
        let mut session = fixture(RaceTrackV1::NeonTokyo, 8);
        publish(&mut session, vec![0; RACE_MAX_TICKS_V1 as usize * 8]);
        let (proof, outcome) = settle_both(&session);
        assert_eq!(outcome.terminal_tick, RACE_MAX_TICKS_V1);
        assert!(proof.encode().len() <= profile().maximum_proof_bytes as usize);
        session.phase = GamePhaseV1::Settled;
        session.result = Some(outcome);
        session.terminal_at_height = Some(410);
        session.verification_id = Some(verification_id(&session, &proof.statement));
        refresh(&mut session);
        validate_retained_stock_history_v1(&session).unwrap();
        assert!(derive_stock_settlement_v1(&session).is_err());
        session.result.as_mut().unwrap().terminal_tick -= BATCH;
        assert!(validate_retained_stock_history_v1(&session).is_err());
    }
    #[test]
    fn remaining_claims_must_match_the_original_slot_awards() {
        let mut session = fixture(RaceTrackV1::Harbor, 2);
        session.manifest.payout_policy = GamePayoutPolicyV1::EqualWinnersOrRefund;
        session.manifest_hash =
            game_message_hash_v1(&session.network_id, "session-manifest", &session.manifest);
        session.stake = 3_u32.into();
        session.liability = 6_u32.into();
        force(&mut session, &[1]);
        let (proof, outcome) = derive_stock_settlement_v1(&session).unwrap();
        session.phase = GamePhaseV1::Settled;
        session.result = Some(outcome);
        session.verification_id = Some(verification_id(&session, &proof.statement));
        session.terminal_at_height = Some(9);
        session.liability = 2_u32.into();
        session
            .payout_claims
            .push(iroha_data_model::game::GamePayoutClaimV1 {
                slot: 0,
                amount: 6_u32.into(),
                remaining: 2_u32.into(),
            });
        refresh(&mut session);
        validate_retained_stock_history_v1(&session).unwrap();
        session.payout_claims[0].remaining = 3_u32.into();
        assert!(validate_retained_stock_history_v1(&session).is_err());
        session.liability = 3_u32.into();
        session.payout_claims[0].slot = 1;
        assert!(validate_retained_stock_history_v1(&session).is_err());
        session.payout_claims[0].slot = 0;
        session.payout_claims[0].amount = 4_u32.into();
        assert!(validate_retained_stock_history_v1(&session).is_err());
    }
    #[test]
    fn browser_finish_vectors_freeze_at_the_first_boundary_and_check_later_history() {
        use iroha_data_model::execution_proofs::RaceResultV1;
        // Generated by sora-cars/scripts/stock-iroha-fixtures.ts from the game's
        // bot driver. The final six ticks are resolved in public forced mode.
        let vectors: [(RaceTrackV1, &[u8], u32, [u32; 2]); 3] = [
            (
                RaceTrackV1::NeonTokyo,
                include_bytes!("../../tests/fixtures/stock/tokyo.controls"),
                5364,
                [5360, 5356],
            ),
            (
                RaceTrackV1::Harbor,
                include_bytes!("../../tests/fixtures/stock/harbor.controls"),
                4116,
                [4112, 4100],
            ),
            (
                RaceTrackV1::Sakura,
                include_bytes!("../../tests/fixtures/stock/sakura.controls"),
                2520,
                [2515, 2517],
            ),
        ];
        for (track, bytes, terminal_tick, finish) in vectors {
            let winner = u8::from(finish[1] < finish[0]);
            assert_eq!(bytes.len(), terminal_tick as usize * 2);
            let (prefix, last) = bytes.split_at(bytes.len() - 12);
            let mut session = fixture(track, 2);
            publish(&mut session, prefix.to_vec());
            let before = session.clone();
            force(&mut session, &[]);
            for (slot, words) in session.forced_batches[0].inputs.iter_mut().enumerate() {
                for (tick, frame) in last.chunks_exact(2).enumerate() {
                    words[2 * tick] = frame[slot];
                }
            }
            redrive(&mut session, &before);
            assert_eq!(session.phase, GamePhaseV1::AwaitingProof);
            let (proof, outcome) = settle_both(&session);
            assert_eq!(outcome.terminal_tick, terminal_tick);
            assert_eq!(outcome.winner_slots, [winner]);
            let result = RaceResultV1::decode(&mut outcome.result.as_slice()).unwrap();
            for car in &result.standings {
                assert_eq!(car.finish_tick, Some(finish[usize::from(car.slot)]));
            }

            // The winner can leave as soon as the race is over.
            let mut at_boundary = session.clone();
            force(&mut at_boundary, &[winner]);
            let (_, unchanged) = derive_stock_settlement_v1(&at_boundary).unwrap();
            assert_eq!(unchanged, outcome);
            force(&mut session, &[]);
            force(&mut session, &[winner]);
            let (late_proof, late) = derive_stock_settlement_v1(&session).unwrap();
            assert_eq!(late, outcome);
            assert_ne!(
                proof.statement.transcript_root,
                late_proof.statement.transcript_root
            );
            assert_ne!(proof.proof_bytes, late_proof.proof_bytes);
            assert!(verify_stock_settlement_v1(&session, &proof, &outcome).is_err());
            session.forced_batches[1].inputs[0][0] = 64;
            refresh(&mut session);
            assert!(derive_stock_settlement_v1(&session).is_err());
        }
    }
    #[test]
    fn a_finished_driver_can_leave_while_the_others_still_race() {
        let bytes: &[u8] = include_bytes!("../../tests/fixtures/stock/harbor.controls");
        // Slot 1 finishes at 4100 and slot 0 at 4112. Leave at the boundary between them.
        let tick = 4_104;
        for (absent, winners) in [(1, vec![1_u8]), (0, vec![1])] {
            let mut session = fixture(RaceTrackV1::Harbor, 2);
            publish(&mut session, bytes[..tick * 2].to_vec());
            assert!(!session.checkpoint.as_ref().unwrap().checkpoint.terminal);
            session.phase = GamePhaseV1::ForcedCommit;
            assert!(derive_stock_settlement_v1(&session).is_err());
            force(&mut session, &[absent]);
            session.phase = GamePhaseV1::AwaitingProof;
            validate_retained_stock_history_v1(&session).unwrap();
            let (_, outcome) = settle_both(&session);
            assert_eq!(outcome.winner_slots, winners);
            assert_eq!(outcome.terminal_tick as usize, tick);
        }
        // Three drivers. The remaining two finish their race after the winner leaves.
        let mut session = fixture(RaceTrackV1::Harbor, 3);
        let widen = |rows: &[u8]| -> Vec<u8> {
            rows.chunks_exact(2)
                .flat_map(|row| [row[0], row[1], 0])
                .collect()
        };
        publish(&mut session, widen(&bytes[..tick * 2]));
        session.phase = GamePhaseV1::ForcedCommit;
        force(&mut session, &[1]);
        assert!(derive_stock_settlement_v1(&session).is_err());
        force(&mut session, &[0]);
        let (_, outcome) = derive_stock_settlement_v1(&session).unwrap();
        assert_eq!(outcome.winner_slots, [1]);
        // Nobody finished, so a driver that leaves still forfeits.
        let mut session = fixture(RaceTrackV1::Harbor, 2);
        publish(&mut session, bytes[..1200].to_vec());
        force(&mut session, &[1]);
        let (_, outcome) = derive_stock_settlement_v1(&session).unwrap();
        assert_eq!(outcome.winner_slots, [0]);
    }

    #[test]
    fn a_later_joint_history_supersedes_unresolved_controls() {
        use iroha_data_model::game::GameCommitmentSetV1;
        let mut session = fixture(RaceTrackV1::NeonTokyo, 2);
        publish(&mut session, vec![1; 12]);
        let checkpoint = session.checkpoint.as_ref().unwrap().checkpoint;
        session.pending_certificate = Some(GameCommitmentSetV1 {
            session_id: session.session_id,
            epoch: 0,
            start_tick: 6,
            parent_transcript_root: checkpoint.transcript_root,
            commitments: vec![Hash::new(b"a"), Hash::new(b"b")],
            signatures: Vec::new(),
        });
        for phase in [
            GamePhaseV1::Playing,
            GamePhaseV1::SelectingCheckpoint,
            GamePhaseV1::ForcedCommit,
            GamePhaseV1::ForcedReveal,
        ] {
            session.phase = phase;
            assert!(derive_stock_checkpoint_v1(&session, &[1; 12]).is_err());
            assert_eq!(
                derive_stock_checkpoint_v1(&session, &[1; 24]).unwrap().tick,
                12
            );
            let mut changed = [1; 24];
            changed[0] = 2;
            assert!(derive_stock_checkpoint_v1(&session, &changed).is_err());
        }
        // A resolved batch starts a new epoch. Older certificates cannot replace it.
        session.pending_certificate = None;
        let old = derive_stock_checkpoint_v1(&session, &[1; 24]).unwrap();
        force(&mut session, &[]);
        let mut replay = vec![1; 12];
        replay.extend([0; 24]);
        let new = derive_stock_checkpoint_v1(&session, &replay).unwrap();
        assert_eq!((old.epoch, new.epoch), (0, 1));
        assert!(derive_stock_checkpoint_v1(&session, &[1; 36]).is_err());
        session.phase = GamePhaseV1::AwaitingProof;
        assert!(derive_stock_checkpoint_v1(&session, &replay).is_err());
    }

    const RACES: [(RaceTrackV1, &[u8]); 3] = [
        (
            RaceTrackV1::NeonTokyo,
            include_bytes!("../../tests/fixtures/stock/tokyo.controls"),
        ),
        (
            RaceTrackV1::Harbor,
            include_bytes!("../../tests/fixtures/stock/harbor.controls"),
        ),
        (
            RaceTrackV1::Sakura,
            include_bytes!("../../tests/fixtures/stock/sakura.controls"),
        ),
    ];

    #[test]
    fn the_retained_state_settles_exactly_like_a_full_replay() {
        for (track, bytes) in RACES {
            // One certificate for the whole race, the usual cooperative ending.
            let mut whole = fixture(track, 2);
            publish(&mut whole, bytes.to_vec());
            let (_, cooperative) = settle_both(&whole);

            // The same controls through six forced batches after a shorter certificate.
            // The ledger drives each batch from the state that it kept.
            let split = bytes.len() - 6 * 12;
            let mut forced = fixture(track, 2);
            publish(&mut forced, bytes[..split].to_vec());
            for rows in bytes[split..].chunks_exact(12) {
                assert_ne!(forced.phase, GamePhaseV1::AwaitingProof);
                assert!(settle_stock_v1(&forced, &empty_proof(&forced), &cooperative).is_err());
                let before = forced.clone();
                force(&mut forced, &[]);
                for (slot, words) in forced
                    .forced_batches
                    .last_mut()
                    .unwrap()
                    .inputs
                    .iter_mut()
                    .enumerate()
                {
                    for (tick, row) in rows.chunks_exact(2).enumerate() {
                        words[2 * tick] = row[slot];
                    }
                }
                redrive(&mut forced, &before);
                validate_retained_stock_history_v1(&forced).unwrap();
            }
            assert_eq!(forced.phase, GamePhaseV1::AwaitingProof);
            assert_eq!(forced.simulation_state, whole.simulation_state);
            let (proof, outcome) = settle_both(&forced);
            assert_eq!(outcome, cooperative);
            // A finished race takes no further batch.
            assert!(advance_stock_state_v1(&mut forced.clone()).is_err());

            // Any other state fails the full replay that a restart and a wallet run.
            let state = retained_state(&forced).unwrap();
            for change in 0..8 {
                let mut other = state.clone();
                let car = &mut other.cars[0];
                match change {
                    0 => car.progress_mm -= 1,
                    1 => car.lateral_mm += 1,
                    2 => car.speed_mm_per_tick ^= 1,
                    3 => car.lateral_velocity_mm_per_tick ^= 1,
                    4 => car.boost_energy ^= 1,
                    5 => car.finish_tick = Some(1),
                    6 => car.dnf_tick = Some(0),
                    _ => other.cars.swap(0, 1),
                }
                let mut altered = forced.clone();
                altered.simulation_state = other.encode();
                refresh(&mut altered);
                assert!(
                    validate_retained_stock_history_v1(&altered).is_err(),
                    "change {change}"
                );
                assert!(derive_stock_settlement_v1(&altered).is_err());
            }
            for malformed in [
                Vec::new(),
                [forced.simulation_state.as_slice(), &[0]].concat(),
                forced.simulation_state[..forced.simulation_state.len() - 1].to_vec(),
                fixture(track, 3).simulation_state,
            ] {
                let mut altered = forced.clone();
                altered.simulation_state = malformed;
                refresh(&mut altered);
                assert!(settle_stock_v1(&altered, &proof, &outcome).is_err());
                assert!(validate_retained_stock_history_v1(&altered).is_err());
            }

            // The ledger's shorter check refuses every wrong statement and result.
            for change in 0..9 {
                let (mut proof, mut outcome) = (proof.clone(), outcome.clone());
                let mut session = forced.clone();
                match change {
                    0 => proof.proof_bytes[4] ^= 1,
                    1 => proof.statement.transcript_root = Hash::new(b"other"),
                    2 => proof.statement.outcome_hash = Hash::new(b"other"),
                    3 => proof.statement.dispute_root = Hash::new(b"other"),
                    4 => outcome.winner_slots = vec![1 - outcome.winner_slots[0]],
                    5 => outcome.terminal_tick -= BATCH,
                    6 => outcome.result.push(0),
                    7 => session.revision += 1,
                    _ => session.phase = GamePhaseV1::ForcedCommit,
                }
                assert!(
                    settle_stock_v1(&session, &proof, &outcome).is_err(),
                    "change {change}"
                );
            }
        }
    }

    fn empty_proof(session: &ReplayGameSessionV1) -> ExecutionProofEnvelopeV1 {
        let none = Hash::new([]);
        ExecutionProofEnvelopeV1 {
            version: 1,
            profile_id: session.profile_id,
            proof_bytes: stock_source_commitment_v1(session).to_vec(),
            statement: ExecutionPublicInputsV1 {
                network_id: session.network_id,
                session_id: session.session_id,
                manifest_hash: session.manifest_hash,
                roster_hash: session.roster_hash,
                transcript_root: none,
                dispute_root: session.dispute_root,
                outcome_hash: none,
            },
        }
    }

    /// Times behind the Stock gas weights in `iroha_core::gas`.
    #[test]
    #[ignore = "diagnostic: run alone in release mode with --nocapture"]
    fn stock_work_timings() {
        use std::{hint::black_box, time::Instant};
        fn best<T>(mut run: impl FnMut() -> T) -> f64 {
            (0..60)
                .map(|_| {
                    let start = Instant::now();
                    black_box(run());
                    start.elapsed().as_secs_f64() * 1e6
                })
                .fold(f64::MAX, f64::min)
        }
        let real = RACES[2].1;
        for (name, count, replay) in [
            ("real race", 2_u8, real.to_vec()),
            ("longest race", 2, vec![0; RACE_MAX_TICKS_V1 as usize * 2]),
            ("longest race", 8, vec![0; RACE_MAX_TICKS_V1 as usize * 8]),
        ] {
            let before = fixture(RaceTrackV1::Sakura, count);
            let signed = sign(&before, replay.clone());
            let mut after = before.clone();
            publish(&mut after, replay);
            let (proof, outcome) = settle_both(&after);
            let mut disputed = before.clone();
            let slots = usize::from(count);
            let cut = signed.replay.len() - slots * BATCH as usize;
            publish(&mut disputed, signed.replay[..cut].to_vec());
            let state = disputed.simulation_state.clone();
            force(&mut disputed, &[]);
            disputed.simulation_state = state;
            let message = stock_checkpoint_message_v1(&before, &signed);
            let row = (
                &signed.signatures[0].signature,
                &before.participants[0].input_key,
            );
            println!(
                "STOCK_WORK {name} drivers={count} ticks={} record_bytes={} accept_us={:.0} signature_us={:.0} message_us={:.0} settle_us={:.0} full_replay_settle_us={:.0} forced_step_us={:.0} encode_us={:.0} source_hash_us={:.0} dispute_us={:.0}",
                signed.checkpoint.tick,
                after.encode().len(),
                best(|| accept_stock_checkpoint_v1(&before, &signed).unwrap()),
                best(|| row.0.verify(row.1, &message).unwrap()),
                best(|| stock_checkpoint_message_v1(&before, &signed)),
                best(|| settle_stock_v1(&after, &proof, &outcome).unwrap()),
                best(|| verify_stock_settlement_v1(&after, &proof, &outcome).unwrap()),
                best(|| advance_stock_state_v1(&mut disputed.clone()).unwrap()),
                best(|| after.encode()),
                best(|| stock_source_commitment_v1(&after)),
                best(|| replay_game_dispute_root_v1(&after)),
            );
        }
    }

    /// Re-run this named test with --nocapture to supply the isolated SDK
    /// integration runner with the public Torii and bare Norito originals.
    #[test]
    fn stock_native_wallet_vector() {
        use iroha_data_model::{account::address::ChainDiscriminantGuard, game::GamePayoutClaimV1};
        let _network = ChainDiscriminantGuard::enter(753);
        let mut session = fixture(RaceTrackV1::Harbor, 2);
        session.manifest.payout_policy = GamePayoutPolicyV1::EqualWinnersOrRefund;
        session.manifest_hash =
            game_message_hash_v1(&session.network_id, "session-manifest", &session.manifest);
        session.stake = 3_u32.into();
        session.liability = 6_u32.into();
        publish(&mut session, vec![1; 12]);
        force(&mut session, &[1]);
        assert_eq!(session.revision, 3);
        let (proof, outcome) = derive_stock_settlement_v1(&session).unwrap();
        assert_eq!(outcome.winner_slots, [0]);
        verify_stock_settlement_v1(&session, &proof, &outcome).unwrap();
        let mut settled = session.clone();
        settled.phase = GamePhaseV1::Settled;
        settled.result = Some(outcome.clone());
        settled.verification_id = Some(verification_id(&session, &proof.statement));
        settled.terminal_at_height = Some(9);
        settled.liability = 2_u32.into();
        settled.payout_claims.push(GamePayoutClaimV1 {
            slot: 0,
            amount: 6_u32.into(),
            remaining: 2_u32.into(),
        });
        refresh(&mut settled);
        validate_retained_stock_history_v1(&settled).unwrap();
        let record_json = norito::json::to_json(&session).unwrap();
        let settled_json = norito::json::to_json(&settled).unwrap();
        for (record, json) in [(&session, &record_json), (&settled, &settled_json)] {
            let decoded: ReplayGameSessionV1 = norito::json::from_str(json).unwrap();
            assert_eq!(decoded.encode(), record.encode());
        }
        let signed = session.checkpoint.as_ref().unwrap();
        let vector = norito::json!({
            "session": record_json, "settled": settled_json,
            "record_hex": (hex::encode(session.encode())), "settled_hex": (hex::encode(settled.encode())),
            "proof_hex": (hex::encode(proof.encode())), "outcome_hex": (hex::encode(outcome.encode())),
            "network_hex": (hex::encode(session.network_id.encode())),
            "manifest_hex": (hex::encode(session.manifest.encode())),
            "admission_hex": (hex::encode(GameAdmissionBodyV1::from_replay_session(&session).encode())),
            "checkpoint_hex": (hex::encode(signed.checkpoint.encode())),
            "replay_hex": (hex::encode(&signed.replay)),
            "checkpoint_message_hex": (hex::encode(stock_checkpoint_message_v1(&session, signed)))
        });
        println!("STOCK_VECTOR={}", norito::json::to_json(&vector).unwrap());
    }
}
