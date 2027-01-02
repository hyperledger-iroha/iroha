//! Native, permissionless session lifecycle with wallet-bound funding and proof-only payouts.
use super::{Error, Execute};
use crate::state::{StateReadOnly, StateTransaction, WorldReadOnly};
use iroha_crypto::{Algorithm, Hash, Signature};
use iroha_data_model::{
    IntoKeyValue,
    account::{Account, AccountId},
    asset::{AssetDefinitionId, AssetId},
    execution_proofs::{ExecutionProofEnvelopeV1, ExecutionProofVerificationV1},
    game::*,
    isi::game::*,
};
use iroha_model_base::metadata::Metadata;
#[cfg(test)]
use iroha_primitives::numeric::Numeric;
use iroha_primitives::numeric::{MAX_DECIMAL_SCALE, Quantity};
use mv::storage::StorageReadOnly;
use norito::codec::Encode;
#[path = "game_arena.rs"]
pub mod arena;
#[path = "game_items.rs"]
pub(crate) mod items;
#[path = "game_resources.rs"]
pub(crate) mod resources;

/// Exact one-shot capability produced only after native session admission.
pub(in crate::smartcontracts::isi) struct VerifiedGameMovement {
    session_id: Hash,
    authority: AccountId,
    purpose: VerifiedGameMovementPurpose,
    legs: Vec<(AssetId, AssetId, Quantity)>,
}
/// Closed native purposes; only initial settlement may defer an inadmissible transfer.
pub(in crate::smartcontracts::isi) enum VerifiedGameMovementPurpose {
    Funding,
    Settlement,
    Claim { slot: u8 },
}
impl VerifiedGameMovement {
    pub(in crate::smartcontracts::isi) fn into_parts(
        self,
    ) -> (
        Hash,
        AccountId,
        VerifiedGameMovementPurpose,
        Vec<(AssetId, AssetId, Quantity)>,
    ) {
        (self.session_id, self.authority, self.purpose, self.legs)
    }
}
fn invalid(message: impl Into<String>) -> Error {
    Error::InvariantViolation(message.into().into())
}
pub use iroha_data_model::game::game_custody_account_v1;
/// Check one exact custody key or funded-wallet reference count.
pub(crate) fn retained_game_account(world: &impl WorldReadOnly, account: &AccountId) -> bool {
    world.game_custody_by_account().get(account).is_some()
        || world
            .game_account_references()
            .get(account)
            .is_some_and(|count| *count != 0)
}
/// Check one exact funded-asset reference count.
pub(crate) fn retained_game_asset(world: &impl WorldReadOnly, asset: &AssetDefinitionId) -> bool {
    world
        .game_asset_references()
        .get(asset)
        .is_some_and(|count| *count != 0)
}
fn replay_selected(world: &impl WorldReadOnly) -> bool {
    crate::runtime::stock_replay::selected(world.runtime_selection())
}

fn stock_admission_open(st: &StateTransaction<'_, '_>) -> bool {
    let selection = st.world.runtime_selection();
    iroha_data_model::runtime::STOCK_REPLAY_WIRE_IDS
        .iter()
        .all(|wire| {
            selection
                .bindings
                .iter()
                .find(|binding| binding.wire_id == *wire)
                .is_some_and(|binding| {
                    [binding.interface, binding.implementation]
                        .iter()
                        .all(|id| {
                            crate::runtime::blocking_restriction(selection, id, st.block_height())
                                .is_none()
                        })
                })
        })
}

pub(super) fn get(st: &StateTransaction<'_, '_>, id: &Hash) -> Result<ReplayGameSessionV1, Error> {
    let session = if replay_selected(&st.world) {
        st.world.replay_game_sessions.get(id).cloned()
    } else {
        st.world
            .game_sessions
            .get(id)
            .filter(|row| row.profile_id != stock_replay_profile_id_v1())
            .cloned()
            .map(Into::into)
    }
    .ok_or_else(|| invalid("session does not exist"))?;
    if session.profile_id != session.manifest.profile_id {
        return Err(invalid("session profile differs from its manifest"));
    }
    Ok(session)
}
/// The transaction layer authenticates the authority's committed account key.
/// Any ML-DSA-65 account may relay Stock evidence, including nonparticipants.
fn check_authority(manifest: &GameManifestV1, authority: &AccountId) -> Result<(), Error> {
    if manifest.profile_id == stock_replay_profile_id_v1()
        && authority.single_key_algorithm() != Ok(Algorithm::MlDsa)
    {
        return Err(invalid("Stock requires a single-key ML-DSA-65 account"));
    }
    Ok(())
}
/// Stock uses the exact state-dependent replay relation at settlement. No
/// standalone proof, resource reservation or NFT wager is authorized here.
/// Resolve the fee asset from the original consensus policy only on entry.
/// Changes to later fee policy must never obstruct settlement or refunds.
fn check_stock_asset(
    st: &StateTransaction<'_, '_>,
    manifest: &GameManifestV1,
    asset: &AssetDefinitionId,
) -> Result<(), Error> {
    if manifest.profile_id == stock_replay_profile_id_v1()
        && (manifest.payout_policy != GamePayoutPolicyV1::EqualWinnersOrRefund
            || &crate::executor::root_fees::execution_custody_policy(st)?.fee_asset_id != asset)
    {
        return Err(invalid(
            "Stock stakes require the ledger fee asset and equal winners or refund",
        ));
    }
    Ok(())
}

/// Check the prospective Stock roster before any debit. In particular a
/// controller reused as a gameplay key must not leave an unstartable lobby.
fn check_stock_admission(
    session: &ReplayGameSessionV1,
    entrant: &GameParticipantV1,
) -> Result<(), Error> {
    crate::execution_proofs::validate_game_manifest_v1(&session.manifest)
        .map_err(|e| invalid(format!("compiled Stock manifest rejected: {e}")))?;
    if session.profile_id != stock_replay_profile_id_v1()
        || session.manifest.profile_id != session.profile_id
        || session.manifest_hash
            != game_message_hash_v1(&session.network_id, "session-manifest", &session.manifest)
        || session.custody
            != game_custody_account_v1(
                &session.network_id,
                &session.session_id,
                &session.asset_definition,
            )
        || session.participants.len() >= usize::from(session.manifest.max_participants)
        || !session.payout_claims.is_empty()
    {
        return Err(invalid(
            "Stock funding terms differ from the original lobby",
        ));
    }
    let mut admission = GameAdmissionBodyV1::from_replay_session(session);
    admission.participants.push(GameAdmissionParticipantV1 {
        account: entrant.account.clone(),
        input_key: entrant.input_key.clone(),
        application_data: entrant.application_data.clone(),
    });
    admission
        .validate_for_manifest(&session.manifest)
        .map_err(invalid)?;
    let mut pool = Quantity::zero();
    for player in &admission.participants {
        crate::execution_proofs::validate_game_participant_v1(
            &session.manifest,
            &player.application_data,
        )
        .map_err(|e| invalid(format!("compiled Stock participant rejected: {e}")))?;
    }
    for _ in &session.participants {
        pool = pool
            .checked_add(&session.stake)
            .map_err(|_| invalid("Stock pool overflow"))?;
    }
    if pool != session.liability {
        return Err(invalid(
            "Stock lobby liability differs from admitted stakes",
        ));
    }
    Ok(())
}

fn next_deadline(st: &StateTransaction<'_, '_>, blocks: u64) -> Result<u64, Error> {
    st.block_height()
        .checked_add(blocks)
        .ok_or_else(|| invalid("session deadline height overflow"))
}
/// Start a dispute phase that lasts for both a block count and a minimum time.
/// Before the Stock release is active, the original row has only a height deadline.
fn open_window(
    session: &mut ReplayGameSessionV1,
    st: &StateTransaction<'_, '_>,
    blocks: u64,
    minimum_ms: u64,
) -> Result<(), Error> {
    let height = next_deadline(st, blocks)?;
    let time = if replay_selected(&st.world) {
        st.block_unix_timestamp_ms()
            .checked_add(minimum_ms)
            .ok_or_else(|| invalid("session deadline time overflow"))?
    } else {
        0
    };
    session.deadline_height = height;
    session.deadline_ms = time;
    Ok(())
}
fn input_window(
    session: &mut ReplayGameSessionV1,
    st: &StateTransaction<'_, '_>,
) -> Result<(), Error> {
    open_window(
        session,
        st,
        GAME_INPUT_WINDOW_BLOCKS_V1,
        GAME_INPUT_WINDOW_MS_V1,
    )
}
fn checkpoint_window(
    session: &mut ReplayGameSessionV1,
    st: &StateTransaction<'_, '_>,
) -> Result<(), Error> {
    open_window(
        session,
        st,
        GAME_CHECKPOINT_WINDOW_BLOCKS_V1,
        GAME_CHECKPOINT_WINDOW_MS_V1,
    )
}
fn deadline_passed(session: &ReplayGameSessionV1, st: &StateTransaction<'_, '_>) -> bool {
    session.deadline_passed(st.block_height(), st.block_unix_timestamp_ms())
}
fn active_slots(session: &ReplayGameSessionV1) -> Vec<usize> {
    session
        .participants
        .iter()
        .enumerate()
        .filter_map(|(i, p)| p.dnf_at_tick.is_none().then_some(i))
        .collect()
}
fn verify_signature(
    manifest: &GameManifestV1,
    key: &iroha_crypto::PublicKey,
    signature: &Signature,
    message: &[u8],
) -> Result<(), Error> {
    let algorithm = manifest.gameplay_algorithm();
    if key.try_algorithm().ok() != Some(algorithm)
        || signature.payload().len() != algorithm.signature_payload_len()
    {
        return Err(invalid(
            "session signature does not match its execution profile",
        ));
    }
    super::helpers::verify_signature_for_signer(signature, key, message)
        .map_err(|_| invalid("invalid session gameplay signature"))
}
fn verify_joint(
    session: &ReplayGameSessionV1,
    signatures: &[GameSlotSignatureV1],
    message: &[u8],
) -> Result<(), Error> {
    // Removed participants may still own a winning claim. Their signature remains
    // necessary for optional checkpoints; forced progress never needs it.
    let slots = (0..session.participants.len()).collect::<Vec<_>>();
    if signatures.len() != slots.len() || slots.is_empty() {
        return Err(invalid(
            "session certificate requires every original participant",
        ));
    }
    for (signature, slot) in signatures.iter().zip(slots) {
        if usize::from(signature.slot) != slot {
            return Err(invalid(
                "session certificate slots must be unique and ordered",
            ));
        }
        verify_signature(
            &session.manifest,
            &session.participants[slot].input_key,
            &signature.signature,
            message,
        )?;
    }
    Ok(())
}
pub use iroha_data_model::game::replay_game_dispute_root_v1;
fn changed_reference_count(current: Option<&u32>, add: bool) -> Result<u32, Error> {
    let current = current.copied().unwrap_or_default();
    if add {
        current.checked_add(1)
    } else {
        current.checked_sub(1)
    }
    .ok_or_else(|| invalid("game retention reference count overflow or underflow"))
}
pub(crate) fn referenced_game_wallets(session: &ReplayGameSessionV1) -> Vec<AccountId> {
    if (!session.item_stakes.is_empty() || !session.resources.is_empty())
        && !matches!(session.phase, GamePhaseV1::Settled | GamePhaseV1::Cancelled)
    {
        return session
            .participants
            .iter()
            .map(|participant| participant.account.clone())
            .collect();
    }
    if session.liability.is_zero() {
        return Vec::new();
    }
    if matches!(session.phase, GamePhaseV1::Settled | GamePhaseV1::Cancelled) {
        session
            .payout_claims
            .iter()
            .filter(|claim| !claim.remaining.is_zero())
            .filter_map(|claim| session.participants.get(usize::from(claim.slot)))
            .map(|participant| participant.account.clone())
            .collect()
    } else {
        session
            .participants
            .iter()
            .map(|participant| participant.account.clone())
            .collect()
    }
}
/// Update only the at-most-32 participant keys affected by this transition.
fn update_session_indexes(
    st: &mut StateTransaction<'_, '_>,
    session: &ReplayGameSessionV1,
) -> Result<(), Error> {
    let predecessor;
    let old = if replay_selected(&st.world) {
        st.world.replay_game_sessions.get(&session.session_id)
    } else {
        predecessor = st
            .world
            .game_sessions
            .get(&session.session_id)
            .cloned()
            .map(Into::into);
        predecessor.as_ref()
    };
    if old.is_some_and(|old| {
        old.custody != session.custody || old.asset_definition != session.asset_definition
    }) {
        return Err(invalid("game custody and asset identity are immutable"));
    }
    if old.is_some_and(|old| {
        old.phase != GamePhaseV1::Lobby
            && (!items::same_staked_items(&old.item_stakes, &session.item_stakes)
                || !resources::same_reserved_resources(&old.resources, &session.resources))
    }) {
        return Err(invalid("started game item stakes are immutable"));
    }
    if old.is_some_and(|old| {
        matches!(old.phase, GamePhaseV1::Settled | GamePhaseV1::Cancelled)
            && (old.phase != session.phase
                || old.item_stakes != session.item_stakes
                || old.resources != session.resources
                || old.terminal_at_height != session.terminal_at_height
                || old.result != session.result
                || old.payout_claims.len() != session.payout_claims.len()
                || old
                    .payout_claims
                    .iter()
                    .zip(&session.payout_claims)
                    .any(|(before, after)| {
                        before.slot != after.slot
                            || before.amount != after.amount
                            || after.remaining > before.remaining
                    }))
    }) {
        return Err(invalid(
            "closed game awards are immutable and claims cannot increase",
        ));
    }
    if st
        .world
        .game_custody_by_account
        .get(&session.custody)
        .is_some_and(|id| *id != session.session_id)
    {
        return Err(invalid("game custody is already reserved"));
    }
    if old.is_none()
        && crate::smartcontracts::isi::asset::isi::backs_privacy_pool(st, &session.custody)?
    {
        return Err(invalid("game custody is the reserve of a private pool"));
    }
    let old_funded = old.is_some_and(|old| !old.liability.is_zero());
    let new_funded = !session.liability.is_zero();
    let old_accounts = old.map_or_else(Vec::new, referenced_game_wallets);
    let new_accounts = referenced_game_wallets(session);
    let mut changes = Vec::new();
    for account in &old_accounts {
        if !new_accounts.contains(account) {
            changes.push((
                account.clone(),
                changed_reference_count(st.world.game_account_references.get(account), false)?,
            ));
        }
    }
    for account in &new_accounts {
        if !old_accounts.contains(account) {
            changes.push((
                account.clone(),
                changed_reference_count(st.world.game_account_references.get(account), true)?,
            ));
        }
    }
    let asset_change = if old_funded == new_funded {
        None
    } else {
        Some(changed_reference_count(
            st.world
                .game_asset_references
                .get(&session.asset_definition),
            new_funded,
        )?)
    };
    st.world
        .game_custody_by_account
        .insert(session.custody.clone(), session.session_id);
    for (account, count) in changes {
        if count == 0 {
            st.world.game_account_references.remove(account);
        } else {
            st.world.game_account_references.insert(account, count);
        }
    }
    if let Some(count) = asset_change {
        if count == 0 {
            st.world
                .game_asset_references
                .remove(session.asset_definition.clone());
        } else {
            st.world
                .game_asset_references
                .insert(session.asset_definition.clone(), count);
        }
    }
    Ok(())
}
fn save(st: &mut StateTransaction<'_, '_>, mut session: ReplayGameSessionV1) -> Result<(), Error> {
    session.revision = session
        .revision
        .checked_add(1)
        .ok_or_else(|| invalid("session revision overflow"))?;
    session.dispute_root = replay_game_dispute_root_v1(&session);
    update_session_indexes(st, &session)?;
    st.world.emit_events(Some(
        iroha_data_model::events::data::game::GameSessionEventV1 {
            session_id: session.session_id,
            revision: session.revision,
            phase: session.phase as u8,
            dispute_root: session.dispute_root,
            payout_claims: session.payout_claims.clone(),
            item_stakes: session.item_stakes.clone(),
            resources: session.resources.clone(),
            terminal_at_height: session.terminal_at_height,
        },
    ));
    if replay_selected(&st.world) {
        st.world
            .replay_game_sessions
            .insert(session.session_id, session);
    } else {
        st.world
            .game_sessions
            .insert(session.session_id, session.try_into().map_err(invalid)?);
    }
    Ok(())
}
/// Check a proposed certificate. For Stock, return the race state at its tick.
/// The ledger keeps that state, so settlement never replays the race again.
fn validate_checkpoint(
    session: &ReplayGameSessionV1,
    checkpoint: &SignedStockCheckpointV1,
) -> Result<Vec<u8>, Error> {
    let cp = &checkpoint.checkpoint;
    let tick_in_range = (session.next_tick..=session.manifest.max_ticks).contains(&cp.tick);
    if cp.session_id != session.session_id
        || cp.epoch != session.epoch
        || !tick_in_range
        || (!cp.terminal
            && !cp
                .tick
                .is_multiple_of(u32::from(session.manifest.batch_ticks)))
    {
        return Err(invalid(
            "session checkpoint has wrong epoch or stale/noncanonical tick",
        ));
    }
    if let Some(old) = &session.checkpoint
        && cp.tick == old.checkpoint.tick
        && cp != &old.checkpoint
    {
        return Err(invalid("conflicting session checkpoint at same tick"));
    }
    if session.profile_id == stock_replay_profile_id_v1() {
        if session
            .pending_certificate
            .as_ref()
            .is_some_and(|frontier| cp.tick <= frontier.start_tick)
            || checkpoint.replay.is_empty()
            || checkpoint.replay.len() > GAME_MAX_CHECKPOINT_REPLAY_BYTES_V1
        {
            return Err(invalid(
                "Stock checkpoint requires a bounded replay beyond any pending controls",
            ));
        }
        verify_joint(
            session,
            &checkpoint.signatures,
            &stock::stock_checkpoint_message_v1(session, checkpoint),
        )?;
        return crate::execution_proofs::accept_stock_checkpoint_v1(session, checkpoint)
            .map_err(|error| invalid(format!("invalid Stock checkpoint: {error}")));
    }
    if !checkpoint.replay.is_empty() {
        return Err(invalid("unexpected checkpoint replay for this profile"));
    }
    verify_joint(
        session,
        &checkpoint.signatures,
        game_message_hash_v1(&session.network_id, "checkpoint", cp).as_ref(),
    )?;
    Ok(Vec::new())
}
fn validate_frontier(
    session: &ReplayGameSessionV1,
    checkpoint: &GameCheckpointV1,
    frontier: &GameCommitmentSetV1,
) -> Result<(), Error> {
    if frontier.session_id != session.session_id
        || frontier.epoch != session.epoch
        || (frontier.start_tick, &frontier.parent_transcript_root)
            != (checkpoint.tick, &checkpoint.transcript_root)
        || frontier.commitments.len() != session.participants.len()
        || checkpoint.terminal
    {
        return Err(invalid(
            "session commitment frontier does not extend exact checkpoint",
        ));
    }
    verify_joint(
        session,
        &frontier.signatures,
        game_commitment_set_hash_v1(&session.network_id, frontier).as_ref(),
    )
}
/// The certificate covers every original slot. A removed Stock slot cannot
/// contribute a commitment or reveal to a later forced batch.
fn frontier_commitments(
    session: &ReplayGameSessionV1,
    frontier: &GameCommitmentSetV1,
) -> Vec<Option<Hash>> {
    let stock = session.profile_id == stock_replay_profile_id_v1();
    frontier
        .commitments
        .iter()
        .zip(&session.participants)
        .map(|(commitment, player)| (!stock || player.dnf_at_tick.is_none()).then_some(*commitment))
        .collect()
}
/// Revalidate retained Stock evidence before a restored session can authorize transitions.
pub(crate) fn validate_restored_game_history(session: &ReplayGameSessionV1) -> Result<(), String> {
    if session.profile_id != stock_replay_profile_id_v1() {
        if session
            .checkpoint
            .as_ref()
            .is_some_and(|signed| !signed.replay.is_empty())
        {
            return Err("unexpected checkpoint replay for this profile".into());
        }
        return Ok(());
    }
    if session.revision == 0
        || (session.phase == GamePhaseV1::Settled) != session.verification_id.is_some()
        || session.dispute_root != replay_game_dispute_root_v1(session)
    {
        return Err("invalid restored Stock revision, receipt or dispute commitment".into());
    }
    if matches!(session.phase, GamePhaseV1::Lobby | GamePhaseV1::Cancelled) {
        if session.checkpoint.is_some()
            || session.pending_certificate.is_some()
            || session.next_tick != 0
            || session.epoch != 0
            || !session.simulation_state.is_empty()
            || !session.input_commitments.is_empty()
            || !session.input_reveals.is_empty()
            || !session.transcript_anchors.is_empty()
            || !session.forced_batches.is_empty()
            || session
                .participants
                .iter()
                .any(|player| player.dnf_at_tick.is_some())
            || session.result.is_some()
            || session.verification_id.is_some()
            || (session.phase == GamePhaseV1::Lobby && session.roster_hash != Hash::new([]))
        {
            return Err("unstarted Stock session contains gameplay evidence".into());
        }
        return Ok(());
    }
    let signed = session
        .checkpoint
        .as_ref()
        .ok_or("started Stock session lacks a checkpoint")?;
    if signed.replay.len() > GAME_MAX_CHECKPOINT_REPLAY_BYTES_V1 {
        return Err("restored Stock checkpoint replay exceeds its bound".into());
    }
    if let Some(frontier) = &session.pending_certificate {
        validate_frontier(session, &signed.checkpoint, frontier)
            .map_err(|error| format!("invalid restored Stock frontier: {error}"))?;
        if session.next_tick != frontier.start_tick
            || !matches!(
                session.phase,
                GamePhaseV1::Playing | GamePhaseV1::SelectingCheckpoint | GamePhaseV1::ForcedReveal
            )
            || (session.phase == GamePhaseV1::ForcedReveal
                && session.input_commitments != frontier_commitments(session, frontier))
        {
            return Err("restored Stock frontier differs from selected controls".into());
        }
    }
    crate::execution_proofs::validate_retained_stock_history_v1(session)
        .map_err(|error| format!("invalid restored Stock history: {error}"))
}
fn validate_invitation(
    session: &ReplayGameSessionV1,
    wallet: &AccountId,
    input_key: &iroha_crypto::PublicKey,
    application_data: &[u8],
    invitation: Option<&Signature>,
) -> Result<(), Error> {
    match (&session.manifest.access, invitation) {
        (GameAccessV1::Public, None) => Ok(()),
        (GameAccessV1::Invite(key), Some(signature)) => verify_signature(
            &session.manifest,
            key,
            signature,
            game_invitation_hash_v1(
                &session.network_id,
                session.session_id,
                wallet,
                input_key,
                application_data,
            )
            .as_ref(),
        ),
        _ => Err(invalid("session invitation missing or not applicable")),
    }
}
impl Execute for OpenGameSessionV1 {
    fn execute(
        self,
        authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if self.manifest.version != 1
            || !(1..=GAME_MAX_PARTICIPANTS_V1)
                .contains(&usize::from(self.manifest.max_participants))
            || self.manifest.min_participants == 0
            || self.manifest.min_participants > self.manifest.max_participants
            || self.manifest.batch_ticks == 0
            || self.manifest.batch_ticks > 256
            || self.manifest.max_ticks == 0
            || self.manifest.max_ticks > 1_000_000
            || !self
                .manifest
                .max_ticks
                .is_multiple_of(u32::from(self.manifest.batch_ticks))
            || self.manifest.max_ticks / u32::from(self.manifest.batch_ticks) > 4096
            || u64::from(self.manifest.max_ticks / u32::from(self.manifest.batch_ticks))
                * u64::from(self.manifest.max_participants)
                * u64::from(self.manifest.max_input_bytes)
                > 4_194_304
            || self.manifest.max_input_bytes == 0
            || self.manifest.max_input_bytes > 4096
            || self.manifest.max_participant_data_bytes > 4096
            || self.manifest.application_parameters.len() > 65536
            || (self.manifest.payout_policy == GamePayoutPolicyV1::NoPayout
                && !self.stake.is_zero())
            || self.join_deadline_height <= st.block_height()
            || self.join_deadline_height > next_deadline(st, 300)?
        {
            return Err(invalid(
                "invalid session rules, positive stake, or bounded join deadline",
            ));
        }
        let selected = replay_selected(&st.world);
        if self.manifest.profile_id == stock_replay_profile_id_v1() && !stock_admission_open(st) {
            return Err(invalid("Stock replay is not selected"));
        }
        if if selected {
            st.world
                .replay_game_sessions
                .get(&self.session_id)
                .is_some()
        } else {
            st.world.game_sessions.get(&self.session_id).is_some()
        } {
            return Err(invalid("session id already used"));
        }
        check_authority(&self.manifest, authority)?;
        if let GameAccessV1::Invite(key) = &self.manifest.access
            && key.try_algorithm().ok() != Some(self.manifest.gameplay_algorithm())
        {
            return Err(invalid(
                "session invitation key does not match its execution profile",
            ));
        }
        st.world.account(authority)?;
        crate::execution_proofs::validate_game_manifest_v1(&self.manifest)
            .map_err(|e| invalid(format!("compiled game manifest rejected: {e}")))?;
        let payout_scale = if self.stake.is_zero() {
            0
        } else {
            check_stock_asset(st, &self.manifest, &self.asset_definition)?;
            if st
                .world
                .asset_definition(&self.asset_definition)?
                .balance_scope_policy()
                != iroha_data_model::asset::AssetBalancePolicy::Global
            {
                return Err(invalid("V1 game stakes require a globally scoped asset"));
            }
            let spec = st.numeric_spec_for(&self.asset_definition)?;
            super::asset::isi::assert_numeric_spec_with(self.stake.as_numeric(), spec)?;
            let scale = spec.scale().unwrap_or(MAX_DECIMAL_SCALE);
            validate_payout_capacity(&self.stake, self.manifest.max_participants, scale)?;
            scale
        };
        let network = *st.network_id();
        let custody = game_custody_account_v1(&network, &self.session_id, &self.asset_definition);
        if st.world.assets_in_account_iter(&custody).next().is_some() {
            return Err(invalid(
                "game custody must be empty before session creation",
            ));
        }
        register_compiled_profile(st, self.manifest.profile_id)?;
        if st.world.account(&custody).is_err() {
            let (id, value) = Account {
                id: custody.clone(),
                metadata: Metadata::default(),
                label: None,
                uaid: None,
                opaque_ids: Vec::new(),
            }
            .into_key_value();
            st.world.accounts.insert(id, value);
        }
        let session = ReplayGameSessionV1 {
            version: 1,
            network_id: network,
            session_id: self.session_id,
            profile_id: self.manifest.profile_id,
            manifest_hash: game_message_hash_v1(&network, "session-manifest", &self.manifest),
            manifest: self.manifest,
            asset_definition: self.asset_definition,
            stake: self.stake,
            payout_scale,
            custody,
            liability: Quantity::zero(),
            payout_claims: Vec::new(),
            item_stakes: Vec::new(),
            resources: Vec::new(),
            participants: Vec::new(),
            roster_hash: Hash::new([]),
            phase: GamePhaseV1::Lobby,
            revision: 0,
            epoch: 0,
            deadline_height: self.join_deadline_height,
            checkpoint: None,
            deadline_ms: 0,
            simulation_state: Vec::new(),
            pending_certificate: None,
            next_tick: 0,
            input_commitments: Vec::new(),
            input_reveals: Vec::new(),
            transcript_anchors: Vec::new(),
            forced_batches: Vec::new(),
            dispute_root: Hash::new([]),
            verification_id: None,
            terminal_at_height: None,
            result: None,
        };
        save(st, session)
    }
}
impl Execute for JoinGameSessionV1 {
    fn execute(
        self,
        authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let mut session = get(st, &self.session_id)?;
        check_authority(&session.manifest, authority)?;
        // The endpoint that displays a lobby cannot authorize a different debit.
        // Compare the wallet-signed terms before all admission and funding work.
        if self.expected_manifest_hash != session.manifest_hash
            || self.expected_asset_definition != session.asset_definition
            || self.expected_stake != session.stake
        {
            return Err(invalid(
                "wallet-approved game entry terms do not match the session",
            ));
        }
        if !session.stake.is_zero()
            && st
                .world
                .asset_definition(&session.asset_definition)?
                .balance_scope_policy()
                != iroha_data_model::asset::AssetBalancePolicy::Global
        {
            return Err(invalid("V1 game stakes require a globally scoped asset"));
        }
        let profile =
            crate::execution_proofs::compiled_execution_profile_v1(&session.profile_id)
                .ok_or_else(|| invalid("execution profile is not compiled in this runtime"))?;
        if profile.profile_id == stock_replay_profile_id_v1() {
            if !stock_admission_open(st) {
                return Err(invalid("Stock admission is restricted"));
            }
            if !self.resources.is_empty() || session.network_id != *st.network_id() {
                return Err(invalid("Stock requires local fungible-only admission"));
            }
            if !session.stake.is_zero() {
                check_stock_asset(st, &session.manifest, &session.asset_definition)?;
            }
        } else if (!session.stake.is_zero() || !self.resources.is_empty()) && !profile.qualified {
            return Err(invalid(
                "execution proof profile has not passed qualification; funding disabled",
            ));
        }
        if session.phase != GamePhaseV1::Lobby
            || *authority == session.custody
            || st.block_height() > session.deadline_height
            || session.participants.len() >= usize::from(session.manifest.max_participants)
            || self.application_data.len()
                > usize::from(session.manifest.max_participant_data_bytes)
            || self.input_key.try_algorithm().ok() != Some(session.manifest.gameplay_algorithm())
            || session
                .participants
                .iter()
                .any(|p| p.account == *authority || p.input_key == self.input_key)
        {
            return Err(invalid(
                "session seat, wallet or input key is not admissible",
            ));
        }
        // Free sessions bypass numeric funding admission, so validate their
        // authority here as well; every roster entry must name a retained account.
        st.world.account(authority)?;
        validate_invitation(
            &session,
            authority,
            &self.input_key,
            &self.application_data,
            self.invitation.as_ref(),
        )?;
        let participant = GameParticipantV1 {
            account: authority.clone(),
            input_key: self.input_key,
            application_data: self.application_data,
            dnf_at_tick: None,
        };
        if profile.profile_id == stock_replay_profile_id_v1() {
            check_stock_admission(&session, &participant)?;
        }
        let equipment = resources::prepare_admission(st, &session, &participant, &self.resources)?;
        let liability = session
            .liability
            .checked_add(&session.stake)
            .map_err(|_| invalid("session stake liability overflow"))?;
        let movement = VerifiedGameMovement {
            session_id: session.session_id,
            authority: authority.clone(),
            purpose: VerifiedGameMovementPurpose::Funding,
            legs: vec![(
                AssetId::new(session.asset_definition.clone(), authority.clone()),
                AssetId::new(session.asset_definition.clone(), session.custody.clone()),
                session.stake.clone(),
            )],
        };
        if !session.stake.is_zero() {
            super::asset::isi::execute_verified_game_movement(st, movement)?;
        }
        resources::apply_admission(st, &mut session, equipment);
        session.liability = liability;
        session.participants.push(participant);
        save(st, session)
    }
}
impl Execute for StartGameSessionV1 {
    fn execute(
        self,
        authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let mut session = get(st, &self.session_id)?;
        check_authority(&session.manifest, authority)?;
        if session.phase != GamePhaseV1::Lobby
            || session.participants.len() < usize::from(session.manifest.min_participants)
            || (session.participants.len() < usize::from(session.manifest.max_participants)
                && st.block_height() <= session.deadline_height)
        {
            return Err(invalid(
                "session starts when its participant limit is reached or join deadline has passed",
            ));
        }
        let admission = GameAdmissionBodyV1::from_replay_session(&session);
        admission
            .validate_for_manifest(&session.manifest)
            .map_err(invalid)?;
        session.roster_hash =
            game_roster_hash_v1(&session.network_id, &session.session_id, &admission);
        let state_root = crate::execution_proofs::initial_game_state_root_v1(
            &session.network_id,
            &session.manifest,
            u8::try_from(session.participants.len())
                .map_err(|_| invalid("game participant count exceeds its wire bound"))?,
        )
        .map_err(|e| invalid(format!("initial game state rejected: {e}")))?;
        let transcript_root = game_message_hash_v1(
            &session.network_id,
            "input-transcript",
            &GameTranscriptV1 {
                batches: Vec::new(),
                dnf_events: Vec::new(),
            },
        );
        session.checkpoint = Some(SignedStockCheckpointV1 {
            checkpoint: GameCheckpointV1 {
                session_id: session.session_id,
                epoch: session.epoch,
                tick: 0,
                transcript_root,
                state_root,
                terminal: false,
            },
            signatures: Vec::new(),
            replay: Vec::new(),
        });
        if session.profile_id == stock_replay_profile_id_v1() {
            session.simulation_state = crate::execution_proofs::initial_stock_state_v1(
                &session.manifest,
                u8::try_from(session.participants.len())
                    .map_err(|_| invalid("game participant count exceeds its wire bound"))?,
            )
            .map_err(|e| invalid(format!("initial race state rejected: {e}")))?;
        }
        session.phase = GamePhaseV1::Playing;
        session.deadline_height = next_deadline(st, 300)?;
        session.deadline_ms = 0;
        session.input_commitments = vec![None; session.participants.len()];
        session.input_reveals = vec![None; session.participants.len()];
        save(st, session)
    }
}
impl Execute for CommitGameCheckpointV1 {
    fn execute(
        self,
        authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        commit_checkpoint(
            st,
            authority,
            CommitStockCheckpointV1::new(self.session_id, self.checkpoint.into(), self.frontier),
            false,
        )
    }
}
impl Execute for CommitStockCheckpointV1 {
    fn execute(
        self,
        authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        commit_checkpoint(st, authority, self, true)
    }
}

fn commit_checkpoint(
    st: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    incoming: CommitStockCheckpointV1,
    stock: bool,
) -> Result<(), Error> {
    let mut session = get(st, &incoming.session_id)?;
    if stock != (session.profile_id == stock_replay_profile_id_v1())
        || (stock && !replay_selected(&st.world))
    {
        return Err(invalid(
            "checkpoint instruction does not match selected game profile",
        ));
    }
    check_authority(&session.manifest, authority)?;
    let forced = matches!(
        session.phase,
        GamePhaseV1::ForcedCommit | GamePhaseV1::ForcedReveal
    );
    if !forced
        && !matches!(
            session.phase,
            GamePhaseV1::Playing | GamePhaseV1::SelectingCheckpoint
        )
        || (session.phase == GamePhaseV1::SelectingCheckpoint && deadline_passed(&session, st))
    {
        return Err(invalid("session checkpoint phase is sealed"));
    }
    // Every original driver signed a later tick of the current epoch, including
    // the controls that this dispute asks for. It therefore supersedes unresolved
    // forced controls. Otherwise a driver could challenge during live play, or
    // withhold a lost result, and collect the pool when another driver misses a
    // deadline. Each such certificate advances the race, so the number of
    // restarted deadlines is bounded and the newest certificate ends them.
    let tick = incoming.checkpoint.checkpoint.tick;
    if forced && tick <= session.next_tick {
        // Otherwise resumption must certify newly resolved controls in a new epoch.
        if tick != session.next_tick
            || session.phase != GamePhaseV1::ForcedCommit
            || !session.forced_batches.last().is_some_and(|batch| {
                batch
                    .start_tick
                    .checked_add(u32::from(session.manifest.batch_ticks))
                    == Some(tick)
                    && batch.epoch.checked_add(1) == Some(session.epoch)
            })
            || session
                .checkpoint
                .as_ref()
                .is_some_and(|old| tick <= old.checkpoint.tick)
            || session.input_commitments.iter().any(Option::is_some)
        {
            return Err(invalid(
                "session resumption must certify a newly completed forced batch",
            ));
        }
    }
    // A repeat would change nothing except the revision that other receipts name.
    if stock && !forced && tick == session.next_tick && incoming.frontier.is_none() {
        return Err(invalid("Stock checkpoint must advance the session"));
    }
    let simulation_state = validate_checkpoint(&session, &incoming.checkpoint)?;
    if let Some(frontier) = &incoming.frontier {
        validate_frontier(&session, &incoming.checkpoint.checkpoint, frontier)?;
    }
    if let Some(old) = &session.pending_certificate
        && incoming.checkpoint.checkpoint.tick == old.start_tick
        && incoming.frontier.as_ref() != Some(old)
    {
        return Err(invalid(
            "certified pending controls cannot be discarded or replaced",
        ));
    }
    session.next_tick = incoming.checkpoint.checkpoint.tick;
    session.checkpoint = Some(incoming.checkpoint);
    session.simulation_state = simulation_state;
    session.pending_certificate = incoming.frontier;
    if forced {
        session.input_commitments.fill(None);
        session.input_reveals.fill(None);
        session.phase = GamePhaseV1::Playing;
        session.deadline_height = next_deadline(st, 300)?;
        session.deadline_ms = 0;
    }
    // A challenge window always remains fixed even when a terminal certificate arrives.
    if session.phase == GamePhaseV1::Playing
        && session
            .checkpoint
            .as_ref()
            .is_some_and(|c| c.checkpoint.terminal)
    {
        session.phase = GamePhaseV1::AwaitingProof;
    }
    save(st, session)
}
impl Execute for ChallengeGameSessionV1 {
    fn execute(
        self,
        authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let mut session = get(st, &self.session_id)?;
        check_authority(&session.manifest, authority)?;
        if session.phase != GamePhaseV1::Playing || self.epoch != session.epoch {
            return Err(invalid("session challenge is stale or already active"));
        }
        let participant = session
            .participants
            .get(usize::from(self.slot))
            .ok_or_else(|| invalid("unknown session challenger slot"))?;
        if participant.dnf_at_tick.is_some() {
            return Err(invalid("DNF participant cannot restart play"));
        }
        verify_signature(
            &session.manifest,
            &participant.input_key,
            &self.signature,
            game_message_hash_v1(
                &session.network_id,
                "challenge",
                &(session.session_id, session.epoch, self.slot),
            )
            .as_ref(),
        )?;
        session.phase = GamePhaseV1::SelectingCheckpoint;
        checkpoint_window(&mut session, st)?;
        save(st, session)
    }
}
impl Execute for CommitGameInputsV1 {
    fn execute(
        self,
        authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let input = self.input;
        let mut session = get(st, &input.session_id)?;
        check_authority(&session.manifest, authority)?;
        if session.phase != GamePhaseV1::ForcedCommit
            || deadline_passed(&session, st)
            || (input.epoch, input.start_tick) != (session.epoch, session.next_tick)
        {
            return Err(invalid(
                "session input commitment is stale or outside its phase",
            ));
        }
        let slot = usize::from(input.slot);
        let participant = session
            .participants
            .get(slot)
            .ok_or_else(|| invalid("unknown input slot"))?;
        if participant.dnf_at_tick.is_some() {
            return Err(invalid("DNF slot has no gameplay authority"));
        }
        verify_signature(
            &session.manifest,
            &participant.input_key,
            &input.signature,
            game_input_message_hash_v1(&session.network_id, &input).as_ref(),
        )?;
        // An unchanged repeat must not move the revision that a settlement binds.
        if session.input_commitments[slot].is_some() {
            return Err(invalid("session input commitment cannot be replaced"));
        }
        session.input_commitments[slot] = Some(input.commitment);
        if active_slots(&session)
            .iter()
            .all(|slot| session.input_commitments[*slot].is_some())
        {
            session.phase = GamePhaseV1::ForcedReveal;
            input_window(&mut session, st)?;
        }
        save(st, session)
    }
}
impl Execute for RevealGameInputsV1 {
    fn execute(
        self,
        authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let input = self.reveal;
        let mut session = get(st, &input.session_id)?;
        check_authority(&session.manifest, authority)?;
        if session.phase != GamePhaseV1::ForcedReveal
            || deadline_passed(&session, st)
            || (input.epoch, input.start_tick) != (session.epoch, session.next_tick)
            || input.payload.len() > usize::from(session.manifest.max_input_bytes)
        {
            return Err(invalid(
                "session input reveal is stale, oversized or malformed",
            ));
        }
        crate::execution_proofs::validate_game_input_v1(&session.manifest, &input.payload)
            .map_err(|e| invalid(format!("game input payload rejected: {e}")))?;
        let slot = usize::from(input.slot);
        if slot >= session.participants.len()
            || session.participants[slot].dnf_at_tick.is_some()
            || session.input_commitments[slot]
                != Some(game_input_commitment_v1(&session.network_id, &input))
        {
            return Err(invalid(
                "session reveal does not match exact retained commitment",
            ));
        }
        if session.input_reveals[slot].is_some() {
            return Err(invalid("session reveal is already retained"));
        }
        session.input_reveals[slot] = Some(input.payload);
        if active_slots(&session)
            .iter()
            .all(|slot| session.input_reveals[*slot].is_some())
        {
            advance_batch(st, &mut session, false)?;
        }
        save(st, session)
    }
}
fn advance_batch(
    st: &StateTransaction<'_, '_>,
    session: &mut ReplayGameSessionV1,
    expired: bool,
) -> Result<(), Error> {
    let mut dnf_slots = Vec::new();
    for slot in active_slots(session) {
        if session.input_reveals[slot].is_none() {
            if !expired {
                return Err(invalid("session batch lacks required reveal"));
            }
            session.participants[slot].dnf_at_tick = Some(session.next_tick);
            dnf_slots.push(
                u8::try_from(slot).map_err(|_| invalid("game DNF slot exceeds its wire bound"))?,
            );
        }
    }
    if !dnf_slots.is_empty()
        && let Some(checkpoint) = &session.checkpoint
    {
        let anchor = GameTranscriptAnchorV1 {
            tick: checkpoint.checkpoint.tick,
            transcript_root: checkpoint.checkpoint.transcript_root,
        };
        if session.transcript_anchors.last() != Some(&anchor) {
            if session.transcript_anchors.len() >= GAME_MAX_PARTICIPANTS_V1 {
                return Err(invalid("session authority-shrink anchor bound exceeded"));
            }
            session.transcript_anchors.push(anchor);
        }
    }
    session.forced_batches.push(GameForcedBatchV1 {
        epoch: session.epoch,
        start_tick: session.next_tick,
        inputs: session
            .input_reveals
            .iter()
            .map(|controls| controls.clone().unwrap_or_default())
            .collect(),
        dnf_slots,
    });
    session.next_tick = session
        .next_tick
        .checked_add(u32::from(session.manifest.batch_ticks))
        .ok_or_else(|| invalid("session tick overflow"))?;
    session.epoch = session
        .epoch
        .checked_add(1)
        .ok_or_else(|| invalid("session epoch overflow"))?;
    session.pending_certificate = None;
    session.input_commitments.fill(None);
    session.input_reveals.fill(None);
    // Drive the six new ticks now. A race that is over leaves the dispute at once,
    // so nobody pays for further steps that cannot change its result.
    let over = if session.profile_id == stock_replay_profile_id_v1() {
        crate::execution_proofs::advance_stock_state_v1(session)
            .map_err(|error| invalid(format!("invalid Stock batch: {error}")))?
    } else {
        session.next_tick >= session.manifest.max_ticks
            || active_slots(session).len() < usize::from(session.manifest.min_participants)
    };
    session.phase = if over {
        GamePhaseV1::AwaitingProof
    } else {
        GamePhaseV1::ForcedCommit
    };
    input_window(session, st)?;
    Ok(())
}
impl Execute for AdvanceGameDeadlineV1 {
    fn execute(
        self,
        authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let mut session = get(st, &self.session_id)?;
        check_authority(&session.manifest, authority)?;
        if !deadline_passed(&session, st) {
            return Err(invalid("session deadline has not expired"));
        }
        match session.phase {
            GamePhaseV1::Playing => {
                session.phase = GamePhaseV1::SelectingCheckpoint;
                checkpoint_window(&mut session, st)?;
            }
            GamePhaseV1::SelectingCheckpoint => {
                if session
                    .checkpoint
                    .as_ref()
                    .is_some_and(|c| c.checkpoint.terminal)
                {
                    session.phase = GamePhaseV1::AwaitingProof;
                } else if let Some(frontier) = &session.pending_certificate {
                    session.input_commitments = frontier_commitments(&session, frontier);
                    session.phase = GamePhaseV1::ForcedReveal;
                    input_window(&mut session, st)?;
                } else {
                    session.phase = GamePhaseV1::ForcedCommit;
                    input_window(&mut session, st)?;
                }
            }
            GamePhaseV1::ForcedCommit => {
                session.phase = GamePhaseV1::ForcedReveal;
                input_window(&mut session, st)?;
            }
            GamePhaseV1::ForcedReveal => advance_batch(st, &mut session, true)?,
            _ => return Err(invalid("session has no advanceable deadline")),
        }
        save(st, session)
    }
}
/// Divide at the immutable quantum, awarding at most one extra unit per ordered winner.
fn winner_amounts(
    pool: &Quantity,
    recipient_count: usize,
    scale: u32,
) -> Result<Vec<Quantity>, Error> {
    iroha_data_model::game::game_winner_amounts_v1(pool, recipient_count, scale).map_err(invalid)
}
/// Reject otherwise legal large stakes whose fractional winnings cannot be represented.
/// This bounded admission check runs before custody can receive any entry funds.
fn validate_payout_capacity(
    stake: &Quantity,
    max_participants: u8,
    scale: u32,
) -> Result<(), Error> {
    let mut pool = Quantity::zero();
    for participants in 1..=usize::from(max_participants) {
        pool = pool
            .checked_add(stake)
            .map_err(|_| invalid("maximum session pool cannot be represented"))?;
        for winners in 1..=participants {
            winner_amounts(&pool, winners, scale)?;
        }
    }
    Ok(())
}
fn refund_amounts(stake: &Quantity, pool: &Quantity, count: usize) -> Result<Vec<Quantity>, Error> {
    let mut remaining = pool.clone();
    let mut amounts = Vec::with_capacity(count);
    for _ in 0..count {
        remaining = remaining
            .checked_sub(stake)
            .map_err(|_| invalid("session refund exceeds liability"))?;
        amounts.push(stake.clone());
    }
    if !remaining.is_zero() {
        return Err(invalid(
            "session refund liability differs from exact original stakes",
        ));
    }
    Ok(amounts)
}
/// Recompute immutable closed-session awards when rebuilding skipped custody guards.
pub(crate) fn expected_game_awards_v1(
    session: &ReplayGameSessionV1,
) -> Result<Vec<(u8, Quantity)>, Error> {
    let refund = match session.phase {
        GamePhaseV1::Cancelled => true,
        GamePhaseV1::Settled => session
            .result
            .as_ref()
            .ok_or_else(|| invalid("settled game has no proved outcome"))?
            .winner_slots
            .is_empty(),
        _ => return Err(invalid("game awards require a closed session")),
    };
    let slots = if refund {
        (0..session.participants.len())
            .map(|slot| {
                u8::try_from(slot).map_err(|_| invalid("game refund slot exceeds its wire bound"))
            })
            .collect::<Result<Vec<_>, _>>()?
    } else {
        session
            .result
            .as_ref()
            .expect("settled outcome checked")
            .winner_slots
            .clone()
    };
    if slots
        .iter()
        .any(|slot| usize::from(*slot) >= session.participants.len())
        || slots.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(invalid("closed game awards have invalid owner slots"));
    }
    let mut pool = Quantity::zero();
    for _ in &session.participants {
        pool = pool
            .checked_add(&session.stake)
            .map_err(|_| invalid("game award pool overflow"))?;
    }
    if pool.is_zero() {
        return Ok(Vec::new());
    }
    let amounts = if refund {
        refund_amounts(&session.stake, &pool, slots.len())?
    } else {
        winner_amounts(&pool, slots.len(), session.payout_scale)?
    };
    Ok(slots
        .into_iter()
        .zip(amounts)
        .filter(|(_, amount)| !amount.is_zero())
        .collect())
}
fn payout(
    st: &mut StateTransaction<'_, '_>,
    session: &mut ReplayGameSessionV1,
    recipients: &[usize],
    refund: bool,
) -> Result<(), Error> {
    if session.liability.is_zero() {
        return Ok(());
    }
    if recipients.is_empty()
        || recipients
            .iter()
            .any(|slot| *slot >= session.participants.len())
        || recipients.windows(2).any(|pair| pair[0] >= pair[1])
        || (refund && recipients != (0..session.participants.len()).collect::<Vec<_>>())
    {
        return Err(invalid("session payout recipients absent or noncanonical"));
    }
    let amounts = if refund {
        refund_amounts(&session.stake, &session.liability, recipients.len())?
    } else {
        winner_amounts(&session.liability, recipients.len(), session.payout_scale)?
    };
    let mut legs = Vec::new();
    let mut claims = Vec::with_capacity(recipients.len());
    for (slot, amount) in recipients.iter().zip(amounts) {
        if !amount.is_zero() {
            claims.push(GamePayoutClaimV1 {
                slot: u8::try_from(*slot)
                    .map_err(|_| invalid("game payout slot exceeds its wire bound"))?,
                amount: amount.clone(),
                remaining: amount.clone(),
            });
            legs.push((
                AssetId::new(session.asset_definition.clone(), session.custody.clone()),
                AssetId::new(
                    session.asset_definition.clone(),
                    session.participants[*slot].account.clone(),
                ),
                amount,
            ));
        }
    }
    let paid = super::asset::isi::execute_verified_game_movement(
        st,
        VerifiedGameMovement {
            session_id: session.session_id,
            authority: session.custody.clone(),
            purpose: VerifiedGameMovementPurpose::Settlement,
            legs,
        },
    )?;
    if paid {
        for claim in &mut claims {
            claim.remaining = Quantity::zero();
        }
        session.liability = Quantity::zero();
    }
    session.payout_claims = claims;
    Ok(())
}
fn validate_statement(
    session: &ReplayGameSessionV1,
    proof: &ExecutionProofEnvelopeV1,
    outcome: &GameOutcomeV1,
) -> Result<(), Error> {
    let statement = &proof.statement;
    let admission = GameAdmissionBodyV1::from_replay_session(session);
    admission
        .validate_for_manifest(&session.manifest)
        .map_err(invalid)?;
    if session.roster_hash
        != game_roster_hash_v1(&session.network_id, &session.session_id, &admission)
    {
        return Err(invalid(
            "proof roster differs from immutable native admission",
        ));
    }
    if proof.version != 1
        || proof.profile_id != session.profile_id
        || statement.network_id != session.network_id
        || statement.session_id != session.session_id
        || statement.roster_hash != session.roster_hash
        || statement.manifest_hash != session.manifest_hash
        || statement.dispute_root != session.dispute_root
        || statement.outcome_hash
            != game_message_hash_v1(&session.network_id, "session-outcome", outcome)
        || outcome.terminal_tick > session.manifest.max_ticks
        || outcome.result.len() > 65536
        || outcome
            .winner_slots
            .iter()
            .any(|slot| usize::from(*slot) >= session.participants.len())
        || outcome
            .winner_slots
            .windows(2)
            .any(|pair| pair[0] >= pair[1])
    {
        return Err(invalid(
            "proof statement or outcome differs from exact native session",
        ));
    }
    if session.forced_batches.is_empty() {
        let checkpoint = session
            .checkpoint
            .as_ref()
            .ok_or_else(|| invalid("session has no terminal certificate"))?;
        if !checkpoint.checkpoint.terminal
            || statement.transcript_root != checkpoint.checkpoint.transcript_root
            || outcome.terminal_tick != checkpoint.checkpoint.tick
        {
            return Err(invalid("proof differs from terminal certified transcript"));
        }
    }
    Ok(())
}
impl Execute for SettleGameSessionV1 {
    fn execute(
        self,
        authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        settle_session(st, authority, self, false)
    }
}
impl Execute for SettleStockSessionV1 {
    fn execute(
        self,
        authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        settle_session(
            st,
            authority,
            SettleGameSessionV1::new(self.session_id, self.proof, self.outcome),
            true,
        )
    }
}
fn settle_session(
    st: &mut StateTransaction<'_, '_>,
    authority: &AccountId,
    incoming: SettleGameSessionV1,
    stock: bool,
) -> Result<(), Error> {
    let mut session = get(st, &incoming.session_id)?;
    if stock != (session.profile_id == stock_replay_profile_id_v1())
        || (stock && !replay_selected(&st.world))
    {
        return Err(invalid(
            "settlement instruction does not match selected game profile",
        ));
    }
    check_authority(&session.manifest, authority)?;
    if !matches!(
        session.phase,
        GamePhaseV1::AwaitingProof | GamePhaseV1::ForcedCommit | GamePhaseV1::ForcedReveal
    ) {
        return Err(invalid(
            "session history selection is not sealed for terminal proof",
        ));
    }
    validate_statement(&session, &incoming.proof, &incoming.outcome)?;
    if session.profile_id == stock_replay_profile_id_v1() {
        // The gas charge covers the declared race length and the winners it pays.
        // Refuse a longer retained history before reading it.
        let covered = incoming
            .outcome
            .terminal_tick
            .checked_add(u32::from(session.manifest.batch_ticks));
        if covered.is_none_or(|tick| session.next_tick > tick) {
            return Err(invalid("Stock settlement declares a shorter race"));
        }
        crate::execution_proofs::settle_stock_v1(&session, &incoming.proof, &incoming.outcome)
    } else {
        crate::execution_proofs::verify_game_proof_for_history_v1(
            &incoming.proof,
            &session.manifest,
            &incoming.outcome,
            crate::execution_proofs::GameProofHistoryV1 {
                checkpoint: session.checkpoint.as_ref().map(|c| &c.checkpoint),
                anchors: &session.transcript_anchors,
                batches: &session.forced_batches,
                participants: &session.participants,
                epoch: session.epoch,
            },
        )
    }
    .map_err(|e| invalid(format!("execution proof rejected: {e}")))?;
    let recipients = if incoming.outcome.winner_slots.is_empty() {
        (0..session.participants.len()).collect::<Vec<_>>()
    } else {
        incoming
            .outcome
            .winner_slots
            .iter()
            .map(|s| usize::from(*s))
            .collect()
    };
    let item_payouts = items::prepare_item_payouts(st, &session, &incoming.outcome.winner_slots)?;
    let verification_id = retain_execution_verification(st, &incoming.proof);
    payout(
        st,
        &mut session,
        &recipients,
        incoming.outcome.winner_slots.is_empty(),
    )?;
    items::apply_item_payouts(st, &mut session, item_payouts);
    session.verification_id = Some(verification_id);
    session.terminal_at_height = Some(st.block_height());
    session.phase = GamePhaseV1::Settled;
    session.result = Some(incoming.outcome);
    save(st, session)
}
fn register_compiled_profile(st: &mut StateTransaction<'_, '_>, id: Hash) -> Result<(), Error> {
    if id == stock_replay_profile_id_v1() && !stock_admission_open(st) {
        return Err(invalid(
            "Stock profile registration requires open admission",
        ));
    }
    let profile = crate::execution_proofs::compiled_execution_profile_v1(&id)
        .ok_or_else(|| invalid("profile is not a compiled immutable execution relation"))?;
    if let Some(existing) = st.world.execution_proof_profiles.get(&id) {
        if existing != &profile {
            return Err(invalid("registered execution profile is immutable"));
        }
    } else {
        st.world.execution_proof_profiles.insert(id, profile);
    }
    Ok(())
}
impl Execute for RegisterExecutionProofProfileV1 {
    fn execute(
        self,
        _authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        register_compiled_profile(st, self.profile_id)
    }
}
/// Retain one compact reference per verified statement. The envelope remains in the block.
fn retain_execution_verification(
    st: &mut StateTransaction<'_, '_>,
    proof: &ExecutionProofEnvelopeV1,
) -> Hash {
    let statement_hash =
        game_message_hash_v1(st.network_id(), "execution-statement", &proof.statement);
    let receipt_id = game_message_hash_v1(
        st.network_id(),
        "execution-proof-verification",
        &(proof.profile_id, statement_hash),
    );
    if st
        .world
        .execution_proof_verifications
        .get(&receipt_id)
        .is_none()
    {
        st.world.execution_proof_verifications.insert(
            receipt_id,
            ExecutionProofVerificationV1 {
                profile_id: proof.profile_id,
                statement_hash,
                proof_hash: Hash::new(proof.encode()),
                verified_at_height: st.block_height(),
            },
        );
    }
    receipt_id
}
impl Execute for VerifyExecutionProofV1 {
    fn execute(
        self,
        _authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        if self.proof.statement.network_id != *st.network_id() {
            return Err(invalid("execution proof belongs to another network"));
        }
        crate::execution_proofs::verify_execution_proof_v1(&self.proof)
            .map_err(|e| invalid(format!("execution proof rejected: {e}")))?;
        register_compiled_profile(st, self.proof.profile_id)?;
        retain_execution_verification(st, &self.proof);
        Ok(())
    }
}
impl Execute for ExpireGameSessionV1 {
    fn execute(
        self,
        authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let mut session = get(st, &self.session_id)?;
        check_authority(&session.manifest, authority)?;
        if session.phase != GamePhaseV1::Lobby
            || st.block_height() <= session.deadline_height
            || session.participants.len() >= usize::from(session.manifest.min_participants)
        {
            return Err(invalid("only expired unstartable session lobbies refund"));
        }
        let item_payouts = items::prepare_item_payouts(st, &session, &[])?;
        if !session.participants.is_empty() {
            let recipients = (0..session.participants.len()).collect::<Vec<_>>();
            payout(st, &mut session, &recipients, true)?;
        }
        items::apply_item_payouts(st, &mut session, item_payouts);
        session.phase = GamePhaseV1::Cancelled;
        session.terminal_at_height = Some(st.block_height());
        let admission = GameAdmissionBodyV1::from_replay_session(&session);
        admission
            .validate_for_manifest(&session.manifest)
            .map_err(invalid)?;
        session.roster_hash =
            game_roster_hash_v1(&session.network_id, &session.session_id, &admission);
        save(st, session)
    }
}

impl Execute for ClaimGamePayoutV1 {
    fn execute(
        self,
        authority: &AccountId,
        st: &mut StateTransaction<'_, '_>,
    ) -> Result<(), Error> {
        let mut session = get(st, &self.session_id)?;
        check_authority(&session.manifest, authority)?;
        check_authority(&session.manifest, &self.destination)?;
        let owner = session
            .participants
            .get(usize::from(self.slot))
            .ok_or_else(|| invalid("unknown payout owner slot"))?;
        let claim_index = session
            .payout_claims
            .iter()
            .position(|claim| claim.slot == self.slot)
            .ok_or_else(|| invalid("session has no payout claim for this slot"))?;
        if !matches!(session.phase, GamePhaseV1::Settled | GamePhaseV1::Cancelled)
            || self.destination == session.custody
            || (self.destination != owner.account && *authority != owner.account)
            || self.amount.is_zero()
            || self.amount > session.payout_claims[claim_index].remaining
        {
            return Err(invalid(
                "payout claim exceeds its remaining amount or wallet authorization",
            ));
        }
        let remaining = session.payout_claims[claim_index]
            .remaining
            .checked_sub(&self.amount)
            .map_err(|_| invalid("payout claim remainder underflow"))?;
        let liability = session
            .liability
            .checked_sub(&self.amount)
            .map_err(|_| invalid("payout claim liability underflow"))?;
        super::asset::isi::execute_verified_game_movement(
            st,
            VerifiedGameMovement {
                session_id: session.session_id,
                authority: authority.clone(),
                purpose: VerifiedGameMovementPurpose::Claim { slot: self.slot },
                legs: vec![(
                    AssetId::new(session.asset_definition.clone(), session.custody.clone()),
                    AssetId::new(session.asset_definition.clone(), self.destination),
                    self.amount,
                )],
            },
        )?;
        session.payout_claims[claim_index].remaining = remaining;
        session.liability = liability;
        save(st, session)
    }
}

impl crate::prelude::ValidSingularQuery for iroha_data_model::query::game::FindGameSessionById {
    fn execute(
        &self,
        state: &impl StateReadOnly,
    ) -> Result<GameSessionRecordV1, iroha_data_model::query::error::QueryExecutionFail> {
        use crate::smartcontracts::isi::query::own_singular_query_value;
        let absent = || {
            iroha_data_model::query::error::QueryExecutionFail::Find(
                iroha_data_model::query::error::FindError::GameSession(self.session_id),
            )
        };
        let world = state.world();
        if replay_selected(world) {
            let row = world
                .replay_game_sessions()
                .get(&self.session_id)
                .filter(|row| row.profile_id != stock_replay_profile_id_v1())
                .ok_or_else(absent)?;
            own_singular_query_value(row)?
                .try_into()
                .map_err(|_| absent())
        } else {
            own_singular_query_value(
                world
                    .game_sessions()
                    .get(&self.session_id)
                    .ok_or_else(absent)?,
            )
        }
    }
}

impl crate::prelude::ValidSingularQuery
    for iroha_data_model::query::game::FindReplayGameSessionById
{
    fn execute(
        &self,
        state: &impl StateReadOnly,
    ) -> Result<ReplayGameSessionV1, iroha_data_model::query::error::QueryExecutionFail> {
        let world = state.world();
        replay_selected(world)
            .then(|| world.replay_game_sessions().get(&self.session_id))
            .flatten()
            .ok_or_else(|| {
                iroha_data_model::query::error::QueryExecutionFail::Find(
                    iroha_data_model::query::error::FindError::GameSession(self.session_id),
                )
            })
            .and_then(crate::smartcontracts::isi::query::own_singular_query_value)
    }
}

impl crate::prelude::ValidSingularQuery
    for iroha_data_model::query::game::FindExecutionProofVerificationById
{
    fn execute(
        &self,
        state: &impl StateReadOnly,
    ) -> Result<ExecutionProofVerificationV1, iroha_data_model::query::error::QueryExecutionFail>
    {
        state
            .world()
            .execution_proof_verifications()
            .get(&self.verification_id)
            .ok_or_else(|| {
                iroha_data_model::query::error::QueryExecutionFail::Find(
                    iroha_data_model::query::error::FindError::ExecutionProofVerification(
                        self.verification_id,
                    ),
                )
            })
            .and_then(crate::smartcontracts::isi::query::own_singular_query_value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        kura::Kura,
        query::store::LiveQueryStore,
        state::{State, World},
    };
    use iroha_crypto::{HashOf, KeyPair};
    use iroha_data_model::{
        NetworkId, Registrable, block::BlockHeader, execution_proofs::RaceTrackV1,
    };
    use iroha_model_base::domain::DomainId;

    pub(super) fn seed_session(st: &mut StateTransaction<'_, '_>, session: ReplayGameSessionV1) {
        update_session_indexes(st, &session).unwrap();
        if replay_selected(&st.world) {
            st.world
                .replay_game_sessions
                .insert(session.session_id, session);
        } else {
            st.world
                .game_sessions
                .insert(session.session_id, session.try_into().unwrap());
        }
    }
    pub(super) fn key(slot: u8) -> KeyPair {
        KeyPair::try_from_seed(vec![slot + 1; 32], Algorithm::Ed25519).unwrap()
    }
    pub(super) fn fixture() -> ReplayGameSessionV1 {
        let network = NetworkId::from_genesis_hash(HashOf::<BlockHeader>::from_untyped_unchecked(
            Hash::prehashed([3; 32]),
        ));
        let session_id = Hash::new(b"session-protocol-adversarial-fixture");
        let asset_definition = AssetDefinitionId::derive_from_components(
            DomainId::try_new("session", "universal").unwrap(),
            "xor".parse().unwrap(),
        );
        let custody = game_custody_account_v1(&network, &session_id, &asset_definition);
        let participants = (0..2)
            .map(|slot| GameParticipantV1 {
                account: AccountId::new(key(slot + 10).public_key().clone()),
                input_key: key(slot).public_key().clone(),
                application_data: vec![slot],
                dnf_at_tick: None,
            })
            .collect::<Vec<_>>();
        let mut session = ReplayGameSessionV1 {
            version: 1,
            network_id: network,
            session_id,
            manifest: GameManifestV1 {
                version: 1,
                application_id: Hash::new(b"generic-session-test-application"),
                profile_id: crate::execution_proofs::race_profile_id_v1(),
                application_parameters: RaceTrackV1::NeonTokyo.encode(),
                min_participants: 2,
                max_participants: 2,
                batch_ticks: 6,
                max_ticks: iroha_data_model::execution_proofs::RACE_MAX_TICKS_V1,
                max_input_bytes: 12,
                max_participant_data_bytes: 1,
                access: GameAccessV1::Public,
                payout_policy: GamePayoutPolicyV1::EqualWinnersOrRefund,
            },
            profile_id: crate::execution_proofs::race_profile_id_v1(),
            manifest_hash: Hash::new(b"manifest-fixture"),
            asset_definition,
            stake: Quantity::one(),
            payout_scale: MAX_DECIMAL_SCALE,
            custody,
            liability: Quantity::from(2_u32),
            payout_claims: Vec::new(),
            item_stakes: Vec::new(),
            resources: Vec::new(),
            participants,
            roster_hash: Hash::new(b"roster"),
            phase: GamePhaseV1::Playing,
            revision: 0,
            epoch: 0,
            deadline_height: 30,
            deadline_ms: 0,
            simulation_state: Vec::new(),
            checkpoint: None,
            pending_certificate: None,
            next_tick: 0,
            input_commitments: vec![None; 2],
            input_reveals: vec![None; 2],
            transcript_anchors: vec![],
            forced_batches: vec![],
            dispute_root: Hash::new([]),
            verification_id: None,
            terminal_at_height: None,
            result: None,
        };
        refresh_fixture_admission(&mut session);
        session
    }
    pub(super) fn refresh_fixture_admission(session: &mut ReplayGameSessionV1) {
        session.manifest_hash =
            game_message_hash_v1(&session.network_id, "session-manifest", &session.manifest);
        session.roster_hash = game_roster_hash_v1(
            &session.network_id,
            &session.session_id,
            &GameAdmissionBodyV1::from_replay_session(session),
        );
    }
    fn state() -> State {
        State::new_for_testing(
            World::default(),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        )
    }
    pub(super) fn payout_state(first_balance: Quantity) -> (State, ReplayGameSessionV1, AccountId) {
        payout_state_with_domain(first_balance, None)
    }
    fn payout_state_with_domain(
        first_balance: Quantity,
        owning_domain: Option<DomainId>,
    ) -> (State, ReplayGameSessionV1, AccountId) {
        use iroha_data_model::{
            asset::{Asset, AssetBalancePolicy, AssetDefinition},
            domain::Domain,
        };
        let mut session = fixture();
        session.participants.push(GameParticipantV1 {
            account: AccountId::new(key(12).public_key().clone()),
            input_key: key(2).public_key().clone(),
            application_data: vec![2],
            dnf_at_tick: None,
        });
        session.manifest.max_participants = 3;
        refresh_fixture_admission(&mut session);
        session.liability = Quantity::from(3_u32);
        session.phase = GamePhaseV1::AwaitingProof;
        let owner = session.participants[0].account.clone();
        let redirect = AccountId::new(key(30).public_key().clone());
        let accounts = session
            .participants
            .iter()
            .map(|participant| Account::new(participant.account.clone()).build(&owner))
            .chain(std::iter::once(
                Account::new(redirect.clone()).build(&owner),
            ))
            .collect::<Vec<_>>();
        let definition = AssetDefinition::numeric(
            session.asset_definition.clone(),
            "Game claim asset".to_owned(),
            AssetBalancePolicy::Global,
            owning_domain,
        )
        .build(&owner);
        let world = World::with_assets(
            [Domain::new(DomainId::try_new("session", "universal").unwrap()).build(&owner)],
            accounts,
            [definition],
            [Asset::new(
                AssetId::of(session.asset_definition.clone(), owner),
                first_balance,
            )],
            [],
        );
        (
            State::new_for_testing(
                world,
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
            ),
            session,
            redirect,
        )
    }
    /// Retain the original bounded claim invocation before borrowing fixture State.
    pub(super) fn payout_transaction<'block, 'state>(
        block: &'block mut crate::state::StateBlock<'state>,
    ) -> StateTransaction<'block, 'state> {
        block.transaction_for_fastpq_testing(Hash::new(b"native-game-claim-fixture"))
    }
    pub(super) fn fund_payout_fixture(
        st: &mut StateTransaction<'_, '_>,
        session: &mut ReplayGameSessionV1,
    ) {
        session.network_id = *st.network_id();
        session.custody = game_custody_account_v1(
            st.network_id(),
            &session.session_id,
            &session.asset_definition,
        );
        let (id, value) = Account::new(session.custody.clone())
            .build(&session.participants[0].account)
            .into_key_value();
        st.world.accounts.insert(id, value);
        super::super::asset::isi::seed_numeric_asset_balance_for_test(
            &mut st.world,
            &AssetId::of(session.asset_definition.clone(), session.custody.clone()),
            &session.liability,
        )
        .unwrap();
        refresh_fixture_admission(session);
        seed_session(st, session.clone());
        st.tx_call_hash = Some(Hash::new(b"native-game-claim-fixture"));
    }
    fn fix_test_awards(st: &mut StateTransaction<'_, '_>, session: &mut ReplayGameSessionV1) {
        // Exercise the exact post-verification payout stage independently from
        // the costly native proof tests. No unverified proof is admitted here.
        payout(st, session, &[0, 1], false).unwrap();
        session.phase = GamePhaseV1::Settled;
        session.terminal_at_height = Some(st.block_height());
        session.result = Some(GameOutcomeV1 {
            terminal_tick: 5400,
            winner_slots: vec![0, 1],
            result: Vec::new(),
        });
        save(st, session.clone()).unwrap();
    }
    fn assert_domain_cannot_consume_game_reserve(
        st: &mut StateTransaction<'_, '_>,
        session: &ReplayGameSessionV1,
        domain: &DomainId,
    ) {
        let before = get(st, &session.session_id).unwrap();
        let assets = st
            .world
            .assets
            .iter()
            .map(|(id, value)| (id.clone(), value.clone()))
            .collect::<Vec<_>>();
        let definition = st
            .world
            .asset_definitions
            .get(&session.asset_definition)
            .unwrap()
            .clone();
        let domain_before = st.world.domains.get(domain).unwrap().clone();
        assert!(
            st.world
                .domain_asset_definitions
                .get(&((domain).clone(), session.asset_definition.clone()))
                .is_some(),
            "the test must exercise actual domain cascade membership"
        );
        let error = iroha_data_model::isi::Unregister::domain(domain.clone())
            .execute(&session.participants[0].account, st)
            .expect_err("domain owner cannot destroy a funded game reserve");
        assert!(
            error
                .to_string()
                .contains("outstanding native game stake or payout claim")
        );
        assert_eq!(get(st, &session.session_id).unwrap(), before);
        assert_eq!(st.world.domains.get(domain), Some(&domain_before));
        assert_eq!(
            st.world.asset_definitions.get(&session.asset_definition),
            Some(&definition)
        );
        assert_eq!(
            st.world
                .assets
                .iter()
                .map(|(id, value)| (id.clone(), value.clone()))
                .collect::<Vec<_>>(),
            assets,
            "the rejection must precede every balance mutation"
        );
        assert!(retained_game_asset(&st.world, &session.asset_definition));
    }
    #[test]
    fn domain_cascade_cannot_destroy_active_game_stakes() {
        let domain = DomainId::try_new("session", "universal").unwrap();
        let (state, mut session, _) =
            payout_state_with_domain(Quantity::one(), Some(domain.clone()));
        session.phase = GamePhaseV1::Playing;
        let mut block = state.block(header());
        let mut st = payout_transaction(&mut block);
        fund_payout_fixture(&mut st, &mut session);
        assert_domain_cannot_consume_game_reserve(&mut st, &session, &domain);
    }
    #[test]
    fn domain_cascade_cannot_destroy_closed_game_payout_claims() {
        let domain = DomainId::try_new("session", "universal").unwrap();
        let huge: Quantity = format!("1{}", "0".repeat(153)).parse().unwrap();
        let (state, mut session, relayer) = payout_state_with_domain(huge, Some(domain.clone()));
        let mut block = state.block(header());
        let mut st = payout_transaction(&mut block);
        fund_payout_fixture(&mut st, &mut session);
        fix_test_awards(&mut st, &mut session);
        let retained = get(&st, &session.session_id).unwrap();
        assert_eq!(retained.phase, GamePhaseV1::Settled);
        assert_eq!(retained.liability, Quantity::from(3_u32));
        assert!(
            retained
                .payout_claims
                .iter()
                .all(|claim| !claim.remaining.is_zero())
        );
        assert_domain_cannot_consume_game_reserve(&mut st, &session, &domain);
        // Rejected domain deletion cannot poison the surviving independent claim.
        ClaimGamePayoutV1::new(
            session.session_id,
            1,
            session.participants[1].account.clone(),
            "1.5".parse().unwrap(),
        )
        .execute(&relayer, &mut st)
        .unwrap();
        assert_eq!(
            get(&st, &session.session_id).unwrap().liability,
            "1.5".parse().unwrap()
        );
        assert_domain_cannot_consume_game_reserve(&mut st, &session, &domain);
    }
    #[test]
    fn rejected_transaction_rolls_back_prior_game_claim_balances_awards_and_events() {
        use crate::{smartcontracts::ivm::cache::IvmCache, tx::AcceptedTransaction};
        use iroha_data_model::{
            events::EventBox,
            prelude::{Json, TransactionBuilder, TransactionParameters},
            transaction::FeePaymentIntent,
        };
        use iroha_primitives::time::TimeSource;

        let huge: Quantity = format!("1{}", "0".repeat(153)).parse().unwrap();
        let (pristine, mut session, relayer) = payout_state(huge);
        let state = crate::pipeline::overlay::test_support::state_after_genesis(pristine.world);
        let next_header = BlockHeader::new(
            iroha_primitives::nonzero!(2_u64),
            state.view().latest_block_hash(),
            None,
            0,
            0,
        );
        let mut block = state.block(next_header);
        {
            // Construct an existing backed award after the proof stage. The
            // transaction below exercises real claim admission and execution;
            // this fixture is not a proof-to-funded-settlement qualification.
            let mut st = payout_transaction(&mut block);
            fund_payout_fixture(&mut st, &mut session);
            fix_test_awards(&mut st, &mut session);
            st.apply();
        }
        let before = block
            .world
            .game_sessions
            .get(&session.session_id)
            .unwrap()
            .clone();
        let balances_before = block
            .world
            .assets
            .iter()
            .map(|(id, value)| (id.clone(), value.clone()))
            .collect::<Vec<_>>();
        let wallets_before = block
            .world
            .game_account_references
            .iter()
            .map(|(account, count)| (account.clone(), *count))
            .collect::<Vec<_>>();
        // Drain fixture events once; no failed execution overlay is manually
        // reverted by this test. The component execution fixture owns rollback.
        assert!(!block.world.take_external_events().is_empty());
        let claim = ClaimGamePayoutV1::new(
            session.session_id,
            1,
            session.participants[1].account.clone(),
            "1.5".parse().unwrap(),
        );
        // Keep signing and admission on one clock so concurrent NTS tests cannot
        // reject the transaction before it reaches the game rollback path.
        let (_clock, time_source) = TimeSource::new_mock(std::time::Duration::from_secs(1));
        let accept = |instructions: Vec<ClaimGamePayoutV1>| {
            let mut metadata = Metadata::default();
            metadata.insert("expires_at_height".parse().unwrap(), Json::new(100_u64));
            metadata.insert("tx_sequence".parse().unwrap(), Json::new(1_u64));
            let signed = TransactionBuilder::new_with_time_source(
                session.network_id,
                relayer.clone(),
                &time_source,
                FeePaymentIntent::authority(Vec::new(), core::num::NonZeroU64::new(50_000_000)),
            )
            .with_metadata(metadata)
            .with_instructions(instructions)
            .sign(key(30).private_key());
            AcceptedTransaction::accept_with_time_source(
                signed,
                &session.network_id,
                std::time::Duration::from_secs(1),
                TransactionParameters::default(),
                &iroha_data_model::crypto_admission_policy::CryptoAdmissionPolicyV1::new(vec![
                    iroha_crypto::Algorithm::Ed25519,
                    iroha_crypto::Algorithm::Secp256k1,
                ])
                .expect("this stateless fixture explicitly selects Ed25519 and Secp256k1"),
                &time_source,
            )
            .expect("canonical signed claim transaction must pass stateless admission")
        };
        let mut cache = IvmCache::new();
        let result = crate::tx::execute_component_transaction_for_testing(
            &mut block,
            accept(vec![claim.clone(), claim.clone()]),
            &mut cache,
            None,
        );
        let error = result.expect_err("the second claim must exceed its now-zero entitlement");
        assert_eq!(
            error,
            iroha_data_model::transaction::error::TransactionRejectionReason::Validation(
                iroha_data_model::ValidationFail::InstructionFailed(invalid(
                    "payout claim exceeds its remaining amount or wallet authorization",
                )),
            ),
            "must reach the later claim after the first changed balances and awards"
        );
        assert_eq!(
            block.world.game_sessions.get(&session.session_id),
            Some(&before)
        );
        assert_eq!(
            block
                .world
                .assets
                .iter()
                .map(|(id, value)| (id.clone(), value.clone()))
                .collect::<Vec<_>>(),
            balances_before
        );
        assert_eq!(
            block
                .world
                .game_account_references
                .iter()
                .map(|(account, count)| (account.clone(), *count))
                .collect::<Vec<_>>(),
            wallets_before
        );
        assert!(block.world.tx_sequences.get(&relayer).is_none());
        assert!(
            block.world.take_external_events().is_empty(),
            "rejected transfer and game-award events must not escape the overlay"
        );

        // The exact same sequence succeeds with only the first claim. This
        // proves the failed transaction neither consumed the award nor merely
        // failed at an unrelated admission gate before reaching the movement.
        let retry = crate::tx::execute_component_transaction_for_testing(
            &mut block,
            accept(vec![claim]),
            &mut cache,
            None,
        );
        retry.expect("the rolled-back award must remain independently payable");
        let paid = block.world.game_sessions.get(&session.session_id).unwrap();
        assert_eq!(paid.liability, "1.5".parse().unwrap());
        assert!(paid.payout_claims[1].remaining.is_zero());
        assert_eq!(paid.payout_claims[1].amount, before.payout_claims[1].amount);
        assert_eq!(block.world.tx_sequences.get(&relayer), Some(&1));
        for account in [&session.custody, &session.participants[1].account] {
            assert_eq!(
                block
                    .world
                    .assets
                    .get(&AssetId::of(
                        session.asset_definition.clone(),
                        account.clone()
                    ))
                    .unwrap()
                    .as_ref(),
                &"1.5".parse::<Quantity>().unwrap()
            );
        }
        assert!(
            block
                .world
                .take_external_events()
                .iter()
                .any(|event| matches!(event, EventBox::Data(_))),
            "the successful claim must actually publish its data events"
        );
    }
    #[test]
    fn destination_overflow_fixes_backed_awards_and_allows_independent_partial_claims() {
        let huge: Quantity = format!("1{}", "0".repeat(153)).parse().unwrap();
        let prize: Quantity = "1.5".parse().unwrap();
        assert!(
            huge.checked_add(&prize).is_err(),
            "the checked 512-bit overflow must be real"
        );
        let (state, mut session, redirect) = payout_state(huge.clone());
        let mut block = state.block(header());
        let mut st = payout_transaction(&mut block);
        fund_payout_fixture(&mut st, &mut session);
        fix_test_awards(&mut st, &mut session);
        let settled = get(&st, &session.session_id).unwrap();
        assert_eq!(settled.phase, GamePhaseV1::Settled);
        assert_eq!(settled.liability, Quantity::from(3_u32));
        assert_eq!(
            settled
                .payout_claims
                .iter()
                .map(|claim| claim.remaining.clone())
                .collect::<Vec<_>>(),
            vec![prize.clone(); 2]
        );
        let first = session.participants[0].account.clone();
        let second = session.participants[1].account.clone();
        let before = settled.clone();
        assert!(
            ClaimGamePayoutV1::new(session.session_id, 0, redirect.clone(), prize.clone())
                .execute(&second, &mut st)
                .is_err()
        );
        assert_eq!(get(&st, &session.session_id).unwrap(), before);
        // Anyone can pay another winner's original wallet even while the first
        // winner's existing balance cannot represent its fractional prize.
        ClaimGamePayoutV1::new(session.session_id, 1, second.clone(), prize.clone())
            .execute(&redirect, &mut st)
            .unwrap();
        assert_eq!(get(&st, &session.session_id).unwrap().liability, prize);
        ClaimGamePayoutV1::new(
            session.session_id,
            0,
            redirect.clone(),
            "0.5".parse().unwrap(),
        )
        .execute(&first, &mut st)
        .unwrap();
        assert_eq!(
            get(&st, &session.session_id).unwrap().payout_claims[0].remaining,
            Quantity::one()
        );
        ClaimGamePayoutV1::new(session.session_id, 0, redirect.clone(), Quantity::one())
            .execute(&first, &mut st)
            .unwrap();
        let paid = get(&st, &session.session_id).unwrap();
        assert!(paid.liability.is_zero());
        assert!(
            paid.payout_claims
                .iter()
                .all(|claim| claim.remaining.is_zero() && claim.amount == "1.5".parse().unwrap())
        );
        assert!(
            ClaimGamePayoutV1::new(session.session_id, 0, redirect.clone(), Quantity::one())
                .execute(&first, &mut st)
                .is_err()
        );
        assert_eq!(
            st.world
                .assets
                .get(&AssetId::of(
                    session.asset_definition.clone(),
                    first.clone()
                ))
                .unwrap()
                .as_ref(),
            &huge
        );
        for wallet in [&second, &redirect] {
            assert_eq!(
                st.world
                    .assets
                    .get(&AssetId::of(
                        session.asset_definition.clone(),
                        wallet.clone()
                    ))
                    .unwrap()
                    .as_ref(),
                &"1.5".parse::<Quantity>().unwrap()
            );
        }
        assert!(!retained_game_account(&st.world, &first));
        assert!(!retained_game_asset(&st.world, &session.asset_definition));
        assert!(retained_game_account(&st.world, &session.custody));
    }
    #[test]
    fn issuer_freezes_defer_payment_without_vetoing_awards_or_releasing_reserves() {
        use iroha_data_model::{
            asset::AssetTransferAvailability::{Disabled, Enabled},
            isi::asset_transfer_control::{
                SetAssetTransferAvailability, SetAssetTransferBlacklist,
            },
        };
        let (state, mut session, relayer) = payout_state(Quantity::one());
        let mut block = state.block(header());
        let mut st = payout_transaction(&mut block);
        fund_payout_fixture(&mut st, &mut session);
        let issuer = session.participants[0].account.clone();
        let second = session.participants[1].account.clone();
        SetAssetTransferAvailability::new(
            session.custody.clone(),
            session.asset_definition.clone(),
            0,
            Enabled,
            Disabled,
            None,
        )
        .execute(&issuer, &mut st)
        .unwrap();
        SetAssetTransferBlacklist::new(
            session.custody.clone(),
            session.asset_definition.clone(),
            true,
        )
        .execute(&issuer, &mut st)
        .unwrap();
        SetAssetTransferAvailability::new(
            second.clone(),
            session.asset_definition.clone(),
            0,
            Disabled,
            Enabled,
            None,
        )
        .execute(&issuer, &mut st)
        .unwrap();
        fix_test_awards(&mut st, &mut session);
        let owed = get(&st, &session.session_id).unwrap();
        assert_eq!(owed.liability, Quantity::from(3_u32));
        assert!(retained_game_account(&st.world, &issuer));
        assert!(retained_game_asset(&st.world, &session.asset_definition));
        SetAssetTransferAvailability::new(
            session.custody.clone(),
            session.asset_definition.clone(),
            1,
            Enabled,
            Enabled,
            None,
        )
        .execute(&issuer, &mut st)
        .unwrap();
        assert!(
            ClaimGamePayoutV1::new(
                session.session_id,
                0,
                issuer.clone(),
                "1.5".parse().unwrap()
            )
            .execute(&relayer, &mut st)
            .is_err(),
            "custody blacklist still applies"
        );
        assert_eq!(get(&st, &session.session_id).unwrap(), owed);
        SetAssetTransferBlacklist::new(
            session.custody.clone(),
            session.asset_definition.clone(),
            false,
        )
        .execute(&issuer, &mut st)
        .unwrap();
        ClaimGamePayoutV1::new(
            session.session_id,
            0,
            issuer.clone(),
            "1.5".parse().unwrap(),
        )
        .execute(&relayer, &mut st)
        .unwrap();
        let remaining = get(&st, &session.session_id).unwrap();
        assert_eq!(remaining.liability, "1.5".parse().unwrap());
        assert!(
            ClaimGamePayoutV1::new(
                session.session_id,
                1,
                second.clone(),
                "1.5".parse().unwrap()
            )
            .execute(&relayer, &mut st)
            .is_err(),
            "recipient incoming restriction still applies"
        );
        assert_eq!(get(&st, &session.session_id).unwrap(), remaining);
        SetAssetTransferAvailability::new(
            second.clone(),
            session.asset_definition.clone(),
            1,
            Enabled,
            Enabled,
            None,
        )
        .execute(&issuer, &mut st)
        .unwrap();
        ClaimGamePayoutV1::new(session.session_id, 1, second, "1.5".parse().unwrap())
            .execute(&relayer, &mut st)
            .unwrap();
        assert!(get(&st, &session.session_id).unwrap().liability.is_zero());
    }
    pub(super) fn header() -> BlockHeader {
        BlockHeader::new(iroha_primitives::nonzero!(1_u64), None, None, 1_000, 0)
    }
    fn signed_checkpoint(
        session: &ReplayGameSessionV1,
        tick: u32,
        terminal: bool,
    ) -> SignedStockCheckpointV1 {
        let checkpoint = GameCheckpointV1 {
            session_id: session.session_id,
            epoch: session.epoch,
            tick,
            transcript_root: Hash::new(b"inputs"),
            state_root: Hash::new(b"state"),
            terminal,
        };
        let digest = game_message_hash_v1(&session.network_id, "checkpoint", &checkpoint);
        let signatures = active_slots(session)
            .into_iter()
            .map(|slot| GameSlotSignatureV1 {
                slot: u8::try_from(slot).expect("fixture value fits u8"),
                signature: Signature::new(
                    key(u8::try_from(slot).expect("fixture value fits u8")).private_key(),
                    digest.as_ref(),
                ),
            })
            .collect();
        SignedStockCheckpointV1 {
            checkpoint,
            signatures,
            replay: Vec::new(),
        }
    }
    #[test]
    fn stock_replay_is_dormant_until_cutover_and_never_uses_the_original_wire() {
        use crate::prelude::ValidSingularQuery;
        use iroha_data_model::query::game::{FindGameSessionById, FindReplayGameSessionById};
        use iroha_data_model::runtime::definition::{RestrictionEntryV1, RestrictionV1};
        let stock = stock_session();
        let session_id = stock.session_id;
        let first = &stock.participants[0].account;
        let ordinary = FindGameSessionById { session_id };
        let replay = FindReplayGameSessionById { session_id };
        let open = OpenGameSessionV1::new(
            session_id,
            stock.manifest.clone(),
            stock.asset_definition.clone(),
            Quantity::zero(),
            10,
        );
        let mut state = state();
        {
            let mut block = state.block(header());
            let mut st = block.transaction();
            assert!(
                open.clone()
                    .execute(first, &mut st)
                    .unwrap_err()
                    .to_string()
                    .contains("Stock replay is not selected")
            );
            assert!(register_compiled_profile(&mut st, stock.profile_id).is_err());
            assert!(
                st.world
                    .execution_proof_profiles
                    .get(&stock.profile_id)
                    .is_none()
            );
            let generic = fixture();
            seed_session(&mut st, generic.clone());
            assert_eq!(
                ordinary.execute(&st).unwrap(),
                generic.clone().try_into().unwrap()
            );
            st.world.replay_game_sessions.insert(session_id, generic);
            assert!(
                replay.execute(&st).is_err(),
                "staged rows must be invisible"
            );
        }
        crate::runtime::stock_replay::install_for_test(&mut state.world);
        let mut block = state.block(header());
        let mut st = block.transaction();
        let generic = fixture();
        seed_session(&mut st, generic.clone());
        assert_eq!(
            ordinary.execute(&st).unwrap(),
            generic.clone().try_into().unwrap()
        );
        assert_eq!(replay.execute(&st).unwrap(), generic);
        assert!(
            CommitStockCheckpointV1::new(session_id, signed_checkpoint(&generic, 1, false), None)
                .execute(first, &mut st)
                .unwrap_err()
                .to_string()
                .contains("does not match")
        );
        seed_session(&mut st, stock.clone());
        assert!(
            CommitGameCheckpointV1::new(
                session_id,
                signed_checkpoint(&generic, 1, false).try_into().unwrap(),
                None
            )
            .execute(first, &mut st)
            .unwrap_err()
            .to_string()
            .contains("does not match")
        );
        assert!(ordinary.execute(&st).is_err());
        assert_eq!(replay.execute(&st).unwrap(), stock);
        assert!(stock_admission_open(&st));
        register_compiled_profile(&mut st, stock.profile_id).unwrap();
        let request: iroha_data_model::isi::InstructionBox =
            CommitStockCheckpointV1::new(session_id, signed_checkpoint(&generic, 1, false), None)
                .into();
        let definition = st
            .world
            .runtime_selection()
            .bindings
            .iter()
            .find(|binding| binding.wire_id == CommitStockCheckpointV1::WIRE_ID)
            .unwrap()
            .implementation;
        for (restriction, allowed) in [
            (RestrictionV1::AdmissionClosed(1), true),
            (RestrictionV1::CompletionOnly(1), true),
            (RestrictionV1::Disabled(1), false),
        ] {
            let selection = st.world.runtime_selection.get_mut();
            selection
                .restrictions
                .retain(|entry| entry.definition != definition);
            selection.restrictions.push(RestrictionEntryV1 {
                definition,
                restriction,
            });
            selection.restrictions.sort_by_key(|entry| entry.definition);
            assert!(!stock_admission_open(&st));
            assert!(register_compiled_profile(&mut st, stock.profile_id).is_err());
            assert_eq!(
                crate::runtime::resolve_executing(&st, &request).is_ok(),
                allowed
            );
        }
        assert_eq!(
            get(&st, &session_id).unwrap(),
            stock,
            "closure must preserve the selected layout"
        );
    }
    fn stock_key(seed: u8) -> KeyPair {
        // Slot zero is a valid signer. Its deterministic seed must still be nonzero.
        let mut material = vec![0x80; 32];
        material[0] = seed;
        KeyPair::try_from_seed(material, Algorithm::MlDsa).unwrap()
    }

    fn stock_session() -> ReplayGameSessionV1 {
        let mut session = fixture();
        session.profile_id = stock_replay_profile_id_v1();
        session.manifest.profile_id = session.profile_id;
        session.manifest.application_id = stock::stock_application_id_v1();
        for (participant, slot) in session.participants.iter_mut().zip(0_u8..) {
            participant.account = AccountId::new(stock_key(32 + slot).public_key().clone());
            participant.input_key = stock_key(slot).public_key().clone();
        }
        refresh_fixture_admission(&mut session);
        session
    }

    #[test]
    fn stock_admission_checks_pool_and_separate_controller_before_debit() {
        let mut lobby = stock_session();
        lobby.phase = GamePhaseV1::Lobby;
        let entrant = lobby.participants.pop().unwrap();
        lobby.liability = lobby.stake.clone();
        lobby.manifest_hash =
            game_message_hash_v1(&lobby.network_id, "session-manifest", &lobby.manifest);
        check_stock_admission(&lobby, &entrant).unwrap();
        let mut shared = entrant.clone();
        shared.account = AccountId::new(shared.input_key.clone());
        assert!(check_stock_admission(&lobby, &shared).is_err());
        let mut wrong = lobby.clone();
        wrong.custody = entrant.account.clone();
        assert!(check_stock_admission(&wrong, &entrant).is_err());
        wrong = lobby.clone();
        wrong.liability = Quantity::zero();
        assert!(check_stock_admission(&wrong, &entrant).is_err());
        wrong = lobby.clone();
        wrong.manifest.application_id = Hash::new(b"different application");
        wrong.manifest_hash =
            game_message_hash_v1(&wrong.network_id, "session-manifest", &wrong.manifest);
        assert!(check_stock_admission(&wrong, &entrant).is_err());
        wrong = lobby;
        wrong.profile_id = crate::execution_proofs::race_profile_id_v1();
        assert!(check_stock_admission(&wrong, &entrant).is_err());
    }

    #[test]
    fn stock_invitation_requires_the_profile_key_and_exact_authorized_join() {
        let mut session = stock_session();
        let issuer = stock_key(66);
        session.manifest.access = GameAccessV1::Invite(issuer.public_key().clone());
        let invited = &session.participants[0];
        let wallet = &invited.account;
        let input = &invited.input_key;
        let digest =
            game_invitation_hash_v1(&session.network_id, session.session_id, wallet, input, &[0]);
        let signed = Signature::new(issuer.private_key(), digest.as_ref());
        validate_invitation(&session, wallet, input, &[0], Some(&signed)).unwrap();
        assert!(validate_invitation(&session, wallet, input, &[1], Some(&signed)).is_err());
        assert!(validate_invitation(&session, wallet, input, &[0], None).is_err());
        session.manifest.access = GameAccessV1::Invite(key(10).public_key().clone());
        let ed = Signature::new(key(10).private_key(), digest.as_ref());
        assert!(validate_invitation(&session, wallet, input, &[0], Some(&ed)).is_err());
    }

    #[test]
    fn stock_challenge_and_forced_input_allow_independent_pq_relayers_only() {
        let mut state = state();
        crate::runtime::stock_replay::install_for_test(&mut state.world);
        let mut block = state.block(header());
        let mut st = block.transaction();
        let mut session = stock_session();
        seed_session(&mut st, session.clone());
        let relayer = AccountId::new(stock_key(75).public_key().clone());
        let ed_relayer = AccountId::new(key(20).public_key().clone());
        assert!(check_authority(&session.manifest, &session.custody).is_err());
        let digest = game_message_hash_v1(
            &session.network_id,
            "challenge",
            &(session.session_id, session.epoch, 0_u8),
        );
        let challenge = ChallengeGameSessionV1 {
            session_id: session.session_id,
            epoch: session.epoch,
            slot: 0,
            signature: Signature::new(stock_key(0).private_key(), digest.as_ref()),
        };
        assert!(challenge.clone().execute(&ed_relayer, &mut st).is_err());
        assert_eq!(get(&st, &session.session_id).unwrap(), session);
        challenge.execute(&relayer, &mut st).unwrap();
        session = get(&st, &session.session_id).unwrap();
        assert_eq!(session.phase, GamePhaseV1::SelectingCheckpoint);
        session.phase = GamePhaseV1::ForcedCommit;
        seed_session(&mut st, session.clone());
        let mut input = GameInputCommitmentV1 {
            session_id: session.session_id,
            epoch: session.epoch,
            start_tick: session.next_tick,
            slot: 0,
            commitment: Hash::new(b"forced controls"),
            signature: Signature::from_bytes(&[]),
        };
        for (epoch, start_tick) in [
            (input.epoch + 1, input.start_tick),
            (input.epoch, input.start_tick + 1),
        ] {
            let mut future = GameInputCommitmentV1 {
                epoch,
                start_tick,
                ..input.clone()
            };
            future.signature = Signature::new(
                stock_key(0).private_key(),
                game_input_message_hash_v1(&session.network_id, &future).as_ref(),
            );
            assert!(
                CommitGameInputsV1::new(future)
                    .execute(&relayer, &mut st)
                    .is_err()
            );
        }
        let message = game_input_message_hash_v1(&session.network_id, &input);
        for wrong in [key(0), stock_key(1), stock_key(32)] {
            input.signature = Signature::new(wrong.private_key(), message.as_ref());
            assert!(
                CommitGameInputsV1::new(input.clone())
                    .execute(&relayer, &mut st)
                    .is_err()
            );
        }
        input.signature = Signature::new(stock_key(0).private_key(), message.as_ref());
        assert!(
            CommitGameInputsV1::new(input.clone())
                .execute(&ed_relayer, &mut st)
                .is_err()
        );
        assert_eq!(get(&st, &session.session_id).unwrap(), session);
        let commitment = input.commitment;
        CommitGameInputsV1::new(input)
            .execute(&relayer, &mut st)
            .unwrap();
        assert_eq!(
            get(&st, &session.session_id).unwrap().input_commitments,
            vec![Some(commitment), None]
        );
    }

    #[test]
    fn stock_checkpoint_binds_replay_and_full_message_before_simulation() {
        let mut session = stock_session();
        let mut signed = signed_checkpoint(&session, 6, false);
        signed.replay = vec![1, 2, 3];
        let message = stock::stock_checkpoint_message_v1(&session, &signed);
        assert!(verify_joint(&session, &signed.signatures, &message).is_err());
        for slot in &mut signed.signatures {
            slot.signature = Signature::new(stock_key(slot.slot).private_key(), &message);
        }
        verify_joint(&session, &signed.signatures, &message).unwrap();
        assert!(verify_joint(&session, &signed.signatures, &message[..32]).is_err());
        assert!(
            validate_checkpoint(&session, &signed).is_err(),
            "signatures cannot authorize an invalid replay"
        );
        signed.replay[0] ^= 1;
        let changed = stock::stock_checkpoint_message_v1(&session, &signed);
        assert!(verify_joint(&session, &signed.signatures, &changed).is_err());
        signed.replay[0] ^= 1;
        let mut frontier = GameCommitmentSetV1 {
            session_id: session.session_id,
            epoch: session.epoch,
            start_tick: signed.checkpoint.tick,
            parent_transcript_root: signed.checkpoint.transcript_root,
            commitments: vec![Hash::new(b"a"), Hash::new(b"b")],
            signatures: Vec::new(),
        };
        let frontier_message = game_commitment_set_hash_v1(&session.network_id, &frontier);
        frontier.signatures = (0..2)
            .map(|slot| GameSlotSignatureV1 {
                slot,
                signature: Signature::new(stock_key(slot).private_key(), frontier_message.as_ref()),
            })
            .collect();
        validate_frontier(&session, &signed.checkpoint, &frontier).unwrap();
        session.participants[1].dnf_at_tick = Some(0);
        assert_eq!(
            frontier_commitments(&session, &frontier),
            vec![Some(frontier.commitments[0]), None]
        );
        session.pending_certificate = Some(frontier.clone());
        let error = validate_checkpoint(&session, &signed).unwrap_err();
        assert!(error.to_string().contains("beyond any pending controls"));
        frontier.signatures[0].signature =
            Signature::new(key(0).private_key(), frontier_message.as_ref());
        assert!(validate_frontier(&session, &signed.checkpoint, &frontier).is_err());
        let generic = fixture();
        let mut ordinary = signed_checkpoint(&generic, 6, false);
        ordinary.replay.push(1);
        assert!(validate_checkpoint(&generic, &ordinary).is_err());
    }

    /// Advance the test block clock only. All retained session data passes through native ISIs.
    fn pass_stock_deadline(st: &mut StateTransaction<'_, '_>, session_id: Hash) {
        let row = get(st, &session_id).unwrap();
        let height = row.deadline_height + 1;
        let time = (height * 1000).max(row.deadline_ms + 1);
        st._curr_block = BlockHeader::new(height.try_into().unwrap(), None, None, time, 0);
    }

    fn advance_stock_deadline(
        st: &mut StateTransaction<'_, '_>,
        session_id: Hash,
        relayer: &AccountId,
    ) {
        pass_stock_deadline(st, session_id);
        AdvanceGameDeadlineV1::new(session_id)
            .execute(relayer, st)
            .unwrap();
    }

    #[test]
    fn stock_nonparticipant_settles_forced_dnf_from_genesis_or_signed_frontier() {
        use iroha_data_model::domain::Domain;
        for publish_prefix in [false, true] {
            let template = stock_session();
            let session_id = template.session_id;
            let first = &template.participants[0].account;
            let relayer = AccountId::new(stock_key(76).public_key().clone());
            let ed = AccountId::new(key(20).public_key().clone());
            let accounts = template
                .participants
                .iter()
                .map(|p| &p.account)
                .chain([&relayer, &ed])
                .map(|id| Account::new(id.clone()).build(first))
                .collect::<Vec<_>>();
            let mut world = World::with_assets(
                [Domain::new(DomainId::try_new("session", "universal").unwrap()).build(first)],
                accounts,
                [],
                [],
                [],
            );
            crate::runtime::stock_replay::install_for_test(&mut world);
            let state = State::new_for_testing(
                world,
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
            );
            let mut block = state.block(header());
            let mut st = block.transaction();
            let open = OpenGameSessionV1::new(
                session_id,
                template.manifest.clone(),
                template.asset_definition.clone(),
                Quantity::zero(),
                10,
            );
            assert!(open.clone().execute(&ed, &mut st).is_err());
            open.execute(first, &mut st).unwrap();
            let lobby = get(&st, &session_id).unwrap();
            validate_restored_game_history(&lobby).unwrap();
            for player in &template.participants {
                let join = JoinGameSessionV1 {
                    session_id,
                    input_key: player.input_key.clone(),
                    application_data: player.application_data.clone(),
                    resources: Vec::new(),
                    invitation: None,
                    expected_manifest_hash: lobby.manifest_hash,
                    expected_asset_definition: lobby.asset_definition.clone(),
                    expected_stake: Quantity::zero(),
                };
                assert!(join.clone().execute(&ed, &mut st).is_err());
                let mut wrong_key = join.clone();
                wrong_key.input_key = key(7).public_key().clone();
                assert!(wrong_key.execute(&player.account, &mut st).is_err());
                join.execute(&player.account, &mut st).unwrap();
            }
            let stake_item = StakeGameItemV1::new(
                session_id,
                "skin$session.universal".parse().unwrap(),
                lobby.manifest_hash,
            );
            assert!(
                stake_item
                    .execute(first, &mut st)
                    .unwrap_err()
                    .to_string()
                    .contains("Stock does not accept NFT")
            );
            StartGameSessionV1::new(session_id)
                .execute(&relayer, &mut st)
                .unwrap();
            let started = get(&st, &session_id).unwrap();
            validate_restored_game_history(&started).unwrap();
            let mut malformed_lobby = lobby.clone();
            malformed_lobby.checkpoint.clone_from(&started.checkpoint);
            assert!(validate_restored_game_history(&malformed_lobby).is_err());
            let reveal = GameInputRevealV1 {
                session_id,
                epoch: 0,
                start_tick: if publish_prefix { 6 } else { 0 },
                slot: 0,
                payload: [1_u8, 0].repeat(6),
                salt: Hash::new(b"fresh test controls"),
            };
            let commitment = game_input_commitment_v1(&started.network_id, &reveal);
            if publish_prefix {
                let replay = vec![1; 12];
                let mut signed = SignedStockCheckpointV1 {
                    checkpoint: crate::execution_proofs::derive_stock_checkpoint_v1(
                        &started, &replay,
                    )
                    .unwrap(),
                    signatures: vec![],
                    replay,
                };
                let sign = |message: &[u8]| {
                    (0..2)
                        .map(|slot| GameSlotSignatureV1 {
                            slot,
                            signature: Signature::new(stock_key(slot).private_key(), message),
                        })
                        .collect::<Vec<_>>()
                };
                signed.signatures = sign(&stock::stock_checkpoint_message_v1(&started, &signed));
                let mut frontier = GameCommitmentSetV1 {
                    session_id,
                    epoch: 0,
                    start_tick: 6,
                    parent_transcript_root: signed.checkpoint.transcript_root,
                    commitments: vec![commitment, Hash::new(b"unrevealed")],
                    signatures: vec![],
                };
                frontier.signatures =
                    sign(game_commitment_set_hash_v1(&started.network_id, &frontier).as_ref());
                CommitStockCheckpointV1::new(session_id, signed, Some(frontier))
                    .execute(&relayer, &mut st)
                    .unwrap();
                let mut retained = get(&st, &session_id).unwrap();
                validate_restored_game_history(&retained).unwrap();
                retained
                    .pending_certificate
                    .as_mut()
                    .unwrap()
                    .signatures
                    .reverse();
                assert!(validate_restored_game_history(&retained).is_err());
            }
            advance_stock_deadline(&mut st, session_id, &relayer);
            advance_stock_deadline(&mut st, session_id, &relayer);
            if !publish_prefix {
                let mut input = GameInputCommitmentV1 {
                    session_id,
                    epoch: 0,
                    start_tick: 0,
                    slot: 0,
                    commitment,
                    signature: Signature::from_bytes(&[]),
                };
                input.signature = Signature::new(
                    stock_key(0).private_key(),
                    game_input_message_hash_v1(&started.network_id, &input).as_ref(),
                );
                CommitGameInputsV1::new(input)
                    .execute(&relayer, &mut st)
                    .unwrap();
                advance_stock_deadline(&mut st, session_id, &relayer);
            }
            RevealGameInputsV1 { reveal }
                .execute(&relayer, &mut st)
                .unwrap();
            validate_restored_game_history(&get(&st, &session_id).unwrap()).unwrap();
            advance_stock_deadline(&mut st, session_id, &relayer);
            let selected = get(&st, &session_id).unwrap();
            assert_eq!(selected.phase, GamePhaseV1::AwaitingProof);
            assert_eq!(selected.forced_batches[0].dnf_slots, vec![1]);
            let (proof, outcome) =
                crate::execution_proofs::derive_stock_settlement_v1(&selected).unwrap();
            assert_eq!(outcome.winner_slots, vec![0]);
            assert!(
                SettleGameSessionV1::new(session_id, proof.clone(), outcome.clone())
                    .execute(&relayer, &mut st)
                    .unwrap_err()
                    .to_string()
                    .contains("does not match")
            );
            let settlement = SettleStockSessionV1::new(session_id, proof, outcome.clone());
            let request: iroha_data_model::isi::InstructionBox = settlement.clone().into();
            assert_eq!(
                crate::runtime::obligations::step(&request, &st.world),
                Some(crate::runtime::obligations::Step::Complete)
            );
            assert!(settlement.clone().execute(&ed, &mut st).is_err());
            let mut changed = settlement.clone();
            changed.proof.proof_bytes[4] ^= 1;
            assert!(changed.execute(&relayer, &mut st).is_err());
            assert_eq!(get(&st, &session_id).unwrap(), selected);
            settlement.clone().execute(&relayer, &mut st).unwrap();
            let closed = get(&st, &session_id).unwrap();
            assert_eq!(closed.phase, GamePhaseV1::Settled);
            assert_eq!(crate::runtime::obligations::step(&request, &st.world), None);
            assert_eq!(closed.result.as_ref(), Some(&outcome));
            assert!(closed.verification_id.is_some());
            validate_restored_game_history(&closed).unwrap();
            assert!(settlement.execute(&relayer, &mut st).is_err());
        }
    }

    /// Open, join and start one Stock race through the native instructions.
    fn started_stock(st: &mut StateTransaction<'_, '_>, relayer: &AccountId) -> Hash {
        let template = stock_session();
        let session_id = template.session_id;
        OpenGameSessionV1::new(
            session_id,
            template.manifest.clone(),
            template.asset_definition.clone(),
            Quantity::zero(),
            10,
        )
        .execute(&template.participants[0].account, st)
        .unwrap();
        let lobby = get(st, &session_id).unwrap();
        for player in &template.participants {
            JoinGameSessionV1 {
                session_id,
                input_key: player.input_key.clone(),
                application_data: player.application_data.clone(),
                resources: Vec::new(),
                invitation: None,
                expected_manifest_hash: lobby.manifest_hash,
                expected_asset_definition: lobby.asset_definition.clone(),
                expected_stake: Quantity::zero(),
            }
            .execute(&player.account, st)
            .unwrap();
        }
        StartGameSessionV1::new(session_id)
            .execute(relayer, st)
            .unwrap();
        session_id
    }

    fn with_stock_state(run: impl FnOnce(&mut StateTransaction<'_, '_>, &AccountId)) {
        use iroha_data_model::domain::Domain;
        let template = stock_session();
        let first = &template.participants[0].account;
        let relayer = AccountId::new(stock_key(76).public_key().clone());
        let accounts = template
            .participants
            .iter()
            .map(|player| &player.account)
            .chain([&relayer])
            .map(|id| Account::new(id.clone()).build(first))
            .collect::<Vec<_>>();
        let mut world = World::with_assets(
            [Domain::new(DomainId::try_new("session", "universal").unwrap()).build(first)],
            accounts,
            [],
            [],
            [],
        );
        crate::runtime::stock_replay::install_for_test(&mut world);
        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(header());
        run(&mut block.transaction(), &relayer);
    }

    /// The certificate that every original driver signs after `replay`.
    fn joint_stock(session: &ReplayGameSessionV1, replay: Vec<u8>) -> SignedStockCheckpointV1 {
        let mut signed = SignedStockCheckpointV1 {
            checkpoint: crate::execution_proofs::derive_stock_checkpoint_v1(session, &replay)
                .unwrap(),
            signatures: Vec::new(),
            replay,
        };
        let message = stock::stock_checkpoint_message_v1(session, &signed);
        signed.signatures = (0_u8..)
            .take(session.participants.len())
            .map(|slot| GameSlotSignatureV1 {
                slot,
                signature: Signature::new(stock_key(slot).private_key(), &message),
            })
            .collect();
        signed
    }

    fn sign_stock_challenge(
        st: &StateTransaction<'_, '_>,
        session_id: Hash,
        slot: u8,
    ) -> ChallengeGameSessionV1 {
        let session = get(st, &session_id).unwrap();
        let digest = game_message_hash_v1(
            &session.network_id,
            "challenge",
            &(session_id, session.epoch, slot),
        );
        ChallengeGameSessionV1 {
            session_id,
            epoch: session.epoch,
            slot,
            signature: Signature::new(stock_key(slot).private_key(), digest.as_ref()),
        }
    }

    fn challenge_stock(
        st: &mut StateTransaction<'_, '_>,
        session_id: Hash,
        slot: u8,
        relayer: &AccountId,
    ) {
        sign_stock_challenge(st, session_id, slot)
            .execute(relayer, st)
            .unwrap();
    }

    /// Six controls that `slot` signs for the current batch, and the matching reveal.
    fn sign_stock_commit(
        st: &StateTransaction<'_, '_>,
        session_id: Hash,
        slot: u8,
    ) -> (CommitGameInputsV1, RevealGameInputsV1) {
        let session = get(st, &session_id).unwrap();
        let reveal = GameInputRevealV1 {
            session_id,
            epoch: session.epoch,
            start_tick: session.next_tick,
            slot,
            payload: [1_u8, 0].repeat(6),
            salt: Hash::new(b"dispute controls"),
        };
        let mut input = GameInputCommitmentV1 {
            session_id,
            epoch: session.epoch,
            start_tick: session.next_tick,
            slot,
            commitment: game_input_commitment_v1(&session.network_id, &reveal),
            signature: Signature::from_bytes(&[]),
        };
        input.signature = Signature::new(
            stock_key(slot).private_key(),
            game_input_message_hash_v1(&session.network_id, &input).as_ref(),
        );
        (
            CommitGameInputsV1::new(input),
            RevealGameInputsV1 { reveal },
        )
    }

    /// Commit six controls for `slot`, and return the matching reveal.
    fn commit_stock(
        st: &mut StateTransaction<'_, '_>,
        session_id: Hash,
        slot: u8,
        relayer: &AccountId,
    ) -> (CommitGameInputsV1, RevealGameInputsV1) {
        let (commit, reveal) = sign_stock_commit(st, session_id, slot);
        commit.clone().execute(relayer, st).unwrap();
        (commit, reveal)
    }

    /// Resolve the forced batch at the current tick. Drivers in `withheld` commit
    /// without a reveal, and everyone who is not named stays silent.
    fn resolve_forced_batch(
        st: &mut StateTransaction<'_, '_>,
        session_id: Hash,
        relayer: &AccountId,
        revealed: &[u8],
        withheld: &[u8],
    ) {
        while matches!(
            get(st, &session_id).unwrap().phase,
            GamePhaseV1::Playing | GamePhaseV1::SelectingCheckpoint
        ) {
            advance_stock_deadline(st, session_id, relayer);
        }
        let epoch = get(st, &session_id).unwrap().epoch;
        let reveals = revealed
            .iter()
            .chain(withheld)
            .map(|slot| (*slot, commit_stock(st, session_id, *slot, relayer).1))
            .collect::<Vec<_>>();
        if get(st, &session_id).unwrap().phase == GamePhaseV1::ForcedCommit {
            advance_stock_deadline(st, session_id, relayer);
        }
        for (slot, reveal) in reveals {
            if revealed.contains(&slot) {
                reveal.execute(relayer, st).unwrap();
            }
        }
        if get(st, &session_id).unwrap().epoch == epoch {
            advance_stock_deadline(st, session_id, relayer);
        }
        let resolved = get(st, &session_id).unwrap();
        assert_eq!(resolved.epoch, epoch + 1);
        validate_restored_game_history(&resolved).unwrap();
    }

    /// Admit `drivers` whose stakes of three units already rest in custody, then
    /// start the race through its native instruction.
    fn started_funded_stock(
        st: &mut StateTransaction<'_, '_>,
        relayer: &AccountId,
        label: &[u8],
        drivers: u8,
    ) -> ReplayGameSessionV1 {
        let mut lobby = stock_session();
        lobby.session_id = Hash::new(label);
        lobby.network_id = *st.network_id();
        lobby.custody = game_custody_account_v1(
            &lobby.network_id,
            &lobby.session_id,
            &lobby.asset_definition,
        );
        lobby.participants = (0..drivers)
            .map(|slot| GameParticipantV1 {
                account: AccountId::new(stock_key(32 + slot).public_key().clone()),
                input_key: stock_key(slot).public_key().clone(),
                application_data: vec![0],
                dnf_at_tick: None,
            })
            .collect();
        lobby.manifest.max_participants = drivers;
        refresh_fixture_admission(&mut lobby);
        lobby.stake = Quantity::from(3_u32);
        lobby.liability = Quantity::from(3 * u32::from(drivers));
        lobby.phase = GamePhaseV1::Lobby;
        lobby.input_commitments.clear();
        lobby.input_reveals.clear();
        lobby.revision = u64::from(drivers) + 1;
        let (id, value) = Account::new(lobby.custody.clone())
            .build(relayer)
            .into_key_value();
        st.world.accounts.insert(id, value);
        super::super::asset::isi::seed_numeric_asset_balance_for_test(
            &mut st.world,
            &AssetId::of(lobby.asset_definition.clone(), lobby.custody.clone()),
            &lobby.liability,
        )
        .unwrap();
        seed_session(st, lobby.clone());
        StartGameSessionV1::new(lobby.session_id)
            .execute(relayer, st)
            .unwrap();
        get(st, &lobby.session_id).unwrap()
    }

    /// State with `count` drivers who hold five units each, and an unfunded relayer.
    fn stock_pool_state(count: u8) -> (State, AssetDefinitionId, Vec<AccountId>, AccountId) {
        use iroha_data_model::{
            asset::{Asset, AssetBalancePolicy, AssetDefinition},
            domain::Domain,
        };
        let asset = stock_session().asset_definition;
        let drivers = (0..count)
            .map(|slot| AccountId::new(stock_key(32 + slot).public_key().clone()))
            .collect::<Vec<_>>();
        let relayer = AccountId::new(stock_key(76).public_key().clone());
        let owner = &drivers[0];
        let mut world = World::with_assets(
            [Domain::new(DomainId::try_new("session", "universal").unwrap()).build(owner)],
            drivers
                .iter()
                .chain([&relayer])
                .map(|id| Account::new(id.clone()).build(owner)),
            [AssetDefinition::numeric(
                asset.clone(),
                "Stock stake".to_owned(),
                AssetBalancePolicy::Global,
                None,
            )
            .build(owner)],
            drivers
                .iter()
                .map(|id| Asset::new(AssetId::of(asset.clone(), id.clone()), 5_u32)),
            [],
        );
        crate::runtime::stock_replay::install_for_test(&mut world);
        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        (state, asset, drivers, relayer)
    }

    /// Times behind the game weights in `crate::gas`. Each step runs in the same
    /// State as an ordinary Transfer, which sets the price of one microsecond.
    /// Signing, the test clock and the preparation of a step are not timed.
    #[test]
    #[ignore = "diagnostic: run alone in release mode with --nocapture"]
    #[allow(clippy::cast_precision_loss, clippy::too_many_lines)]
    fn stock_instruction_timings() {
        use iroha_data_model::isi::{InstructionBox, Transfer};
        use std::time::Instant;
        // The fixture session races on Neon Tokyo, so this is its recorded race.
        const RACE: &[u8] =
            include_bytes!("../../../../iroha_core_privacy/tests/fixtures/stock/tokyo.controls");

        type Step<'a> = &'a dyn Fn(&mut StateTransaction<'_, '_>);
        // Smallest and median microseconds of a step and of the Transfers between its runs.
        struct Timing {
            step: [f64; 2],
            transfer: [f64; 2],
        }
        fn smallest_and_median(mut runs: Vec<f64>) -> [f64; 2] {
            runs.sort_by(f64::total_cmp);
            [runs[0], runs[runs.len() / 2]]
        }
        fn once(
            block: &mut crate::state::StateBlock<'_>,
            prepare: Step<'_>,
            step: Step<'_>,
        ) -> f64 {
            let mut st = payout_transaction(block);
            prepare(&mut st);
            let start = Instant::now();
            step(&mut st);
            start.elapsed().as_secs_f64() * 1e6
        }
        // Every run starts from the same block and is dropped. A Transfer runs before
        // each run of the step, so that other work on the machine slows both alike.
        fn measure(
            block: &mut crate::state::StateBlock<'_>,
            transfer: Step<'_>,
            prepare: Step<'_>,
            step: Step<'_>,
        ) -> Timing {
            let (transfers, steps) = (0..61)
                .map(|_| (once(block, &|_| {}, transfer), once(block, prepare, step)))
                .unzip();
            Timing {
                step: smallest_and_median(steps),
                transfer: smallest_and_median(transfers),
            }
        }
        fn gas(instruction: impl Into<InstructionBox>) -> u64 {
            crate::gas::meter_instruction(&instruction.into(), &crate::gas::DEFAULT_ZK_GAS).unwrap()
        }
        // Read one value from the session that `prepare` leaves behind.
        fn after<T>(
            block: &mut crate::state::StateBlock<'_>,
            prepare: Step,
            read: impl FnOnce(&StateTransaction<'_, '_>) -> T,
        ) -> T {
            let mut st = payout_transaction(block);
            prepare(&mut st);
            read(&st)
        }
        let nothing: Step = &|_| {};
        for (name, count, replay) in [
            ("real", 2_u8, RACE.to_vec()),
            ("longest", 2, vec![0; 8100 * 2]),
            ("longest", 8, vec![0; 8100 * 8]),
        ] {
            let (state, asset, drivers, relayer) = stock_pool_state(count);
            let relayer = &relayer;
            let slots = usize::from(count);
            let mut block = state.block(header());
            let transfer = Transfer::asset_quantity(
                AssetId::of(asset.clone(), drivers[0].clone()),
                1_u32,
                drivers[1].clone(),
            );
            let native: Step<'_> = &|st| {
                transfer.clone().execute(&drivers[0], st).unwrap();
            };
            let best =
                |block: &mut crate::state::StateBlock<'_>, prepare: Step<'_>, step: Step<'_>| {
                    measure(block, native, prepare, step)
                };
            let transfer_gas = gas(transfer.clone()) as f64;
            // The last two columns are the charge at which the step pays as much for
            // its time as a Transfer does, from the smallest and the median times.
            let report = |step: &str, time: Timing, gas: u64| {
                let [us, median] = time.step;
                let [transfer, transfer_median] = time.transfer;
                println!(
                    "STOCK_STEP race={name} drivers={count} step={step} us={us:.1} \
                     median_us={median:.1} transfer_us={transfer:.1} \
                     transfer_median_us={transfer_median:.1} gas={gas} gas_per_us={:.2} \
                     gas_at_transfer_price={:.0} median_gas_at_transfer_price={:.0}",
                    gas as f64 / us,
                    transfer_gas * us / transfer,
                    transfer_gas * median / transfer_median,
                );
            };
            // The commitment to the new State reads the stored row once more. That
            // happens after the instruction, so it is not in the time of any step.
            let row_size = |block: &mut crate::state::StateBlock<'_>, step: &str, id: Hash| {
                let row = after(block, nothing, |st| get(st, &id).unwrap());
                let bytes = row.encode().len();
                let us = (0..60)
                    .map(|_| {
                        let start = Instant::now();
                        std::hint::black_box(Hash::new(row.encode()));
                        start.elapsed().as_secs_f64() * 1e6
                    })
                    .fold(f64::MAX, f64::min);
                println!(
                    "STOCK_ROW race={name} drivers={count} row={step} bytes={bytes} us={us:.1}"
                );
            };
            let time = best(&mut block, nothing, native);
            report("transfer", time, gas(transfer.clone()));

            // Admission, with free seats so that only the session work is timed.
            // A paid seat adds one native Transfer. The last driver joins the
            // largest lobby, and the start reads all of them.
            let mut free = stock_session();
            free.manifest.max_participants = count;
            free.participants = (0..count)
                .map(|slot| GameParticipantV1 {
                    account: drivers[usize::from(slot)].clone(),
                    input_key: stock_key(slot).public_key().clone(),
                    application_data: vec![0],
                    dnf_at_tick: None,
                })
                .collect();
            let open = OpenGameSessionV1::new(
                free.session_id,
                free.manifest.clone(),
                asset.clone(),
                Quantity::zero(),
                10,
            );
            let opened: Step = &|st| open.clone().execute(&drivers[0], st).unwrap();
            let us = best(&mut block, nothing, opened);
            report("open", us, gas(open.clone()));
            let join = |st: &StateTransaction<'_, '_>, slot: usize| {
                let lobby = get(st, &free.session_id).unwrap();
                JoinGameSessionV1 {
                    session_id: free.session_id,
                    input_key: free.participants[slot].input_key.clone(),
                    application_data: free.participants[slot].application_data.clone(),
                    resources: Vec::new(),
                    invitation: None,
                    expected_manifest_hash: lobby.manifest_hash,
                    expected_asset_definition: lobby.asset_definition,
                    expected_stake: Quantity::zero(),
                }
            };
            let waiting: Step = &|st| {
                opened(st);
                for slot in 0..slots - 1 {
                    join(st, slot).execute(&drivers[slot], st).unwrap();
                }
            };
            let last = after(&mut block, waiting, |st| join(st, slots - 1));
            let joined: Step = &|st| {
                last.clone().execute(&drivers[slots - 1], st).unwrap();
            };
            let us = best(&mut block, waiting, joined);
            report("join_without_stake", us, gas(last.clone()));
            let full: Step = &|st| {
                waiting(st);
                joined(st);
            };
            let start = StartGameSessionV1::new(free.session_id);
            let us = best(&mut block, full, &|st| {
                start.clone().execute(relayer, st).unwrap();
            });
            report("start", us, gas(start));

            let mut st = payout_transaction(&mut block);
            let started = started_funded_stock(&mut st, relayer, b"timed race", count);
            let mut long = started_funded_stock(&mut st, relayer, b"race on chain", count);
            // Every tick but the last six goes through a dispute. Nobody drives, so
            // the race stays open and its record grows to the largest size.
            long.phase = GamePhaseV1::ForcedReveal;
            while long.next_tick + 6 < long.manifest.max_ticks {
                long.input_reveals.fill(Some(vec![0; 12]));
                advance_batch(&st, &mut long, false).unwrap();
            }
            assert_eq!(long.phase, GamePhaseV1::ForcedCommit);
            save(&mut st, long.clone()).unwrap();
            st.apply();
            let id = started.session_id;
            let cut = replay.len() - slots * 6;
            let open = joint_stock(&started, replay[..cut].to_vec());
            let frontier = {
                let mut set = GameCommitmentSetV1 {
                    session_id: id,
                    epoch: 0,
                    start_tick: open.checkpoint.tick,
                    parent_transcript_root: open.checkpoint.transcript_root,
                    commitments: vec![Hash::new(b"controls"); slots],
                    signatures: Vec::new(),
                };
                let digest = game_commitment_set_hash_v1(&started.network_id, &set);
                set.signatures = (0..count)
                    .map(|slot| GameSlotSignatureV1 {
                        slot,
                        signature: Signature::new(stock_key(slot).private_key(), digest.as_ref()),
                    })
                    .collect();
                set
            };
            let short = CommitStockCheckpointV1::new(
                id,
                joint_stock(&started, replay[..slots * 6].to_vec()),
                None,
            );
            let us = best(&mut block, nothing, &|st| {
                short.clone().execute(relayer, st).unwrap();
            });
            report("checkpoint_of_six_ticks", us, gas(short.clone()));
            let partial = CommitStockCheckpointV1::new(id, open.clone(), Some(frontier));
            let us = best(&mut block, nothing, &|st| {
                partial.clone().execute(relayer, st).unwrap();
            });
            report("checkpoint_and_frontier", us, gas(partial.clone()));
            let finish = CommitStockCheckpointV1::new(id, joint_stock(&started, replay), None);
            assert!(finish.checkpoint.checkpoint.terminal);
            let us = best(&mut block, nothing, &|st| {
                finish.clone().execute(relayer, st).unwrap();
            });
            report("finish", us, gas(finish.clone()));

            // Dispute steps against the largest certificate that leaves the race open.
            let mut st = payout_transaction(&mut block);
            CommitStockCheckpointV1::new(id, open, None)
                .execute(relayer, &mut st)
                .unwrap();
            st.apply();
            row_size(&mut block, "certificate", id);
            row_size(&mut block, "on_chain", long.session_id);
            let challenge = after(&mut block, nothing, |st| sign_stock_challenge(st, id, 0));
            let us = best(&mut block, nothing, &|st| {
                challenge.clone().execute(relayer, st).unwrap();
            });
            report("challenge", us, gas(challenge.clone()));
            let selecting: Step = &|st| {
                challenge.clone().execute(relayer, st).unwrap();
                pass_stock_deadline(st, id);
            };
            let advance = AdvanceGameDeadlineV1::new(id);
            let us = best(&mut block, selecting, &|st| {
                advance.clone().execute(relayer, st).unwrap();
            });
            report("advance_selection", us, gas(advance));

            // One forced batch after a long certificate, then the same batch at the
            // end of a race that was resolved entirely on chain.
            let forced: Step = &|st| {
                advance_stock_deadline(st, id, relayer);
                advance_stock_deadline(st, id, relayer);
            };
            for (record, id, forced) in [("", id, forced), ("_on_chain", long.session_id, nothing)]
            {
                let signed = after(&mut block, forced, |st| {
                    (0..count)
                        .map(|slot| sign_stock_commit(st, id, slot))
                        .collect::<Vec<_>>()
                });
                let commit = |st: &mut StateTransaction<'_, '_>, slot: usize| {
                    signed[slot].0.clone().execute(relayer, st).unwrap();
                };
                let reveal = |st: &mut StateTransaction<'_, '_>, slot: usize| {
                    signed[slot].1.clone().execute(relayer, st).unwrap();
                };
                let us = best(&mut block, forced, &|st| commit(st, 0));
                report(&format!("commit{record}"), us, gas(signed[0].0.clone()));
                let committed: Step = &|st| {
                    forced(st);
                    (0..slots).for_each(|slot| commit(st, slot));
                };
                let us = best(&mut block, committed, &|st| reveal(st, 0));
                report(&format!("reveal{record}"), us, gas(signed[0].1.clone()));
                let revealed: Step = &|st| {
                    committed(st);
                    (0..slots - 1).for_each(|slot| reveal(st, slot));
                };
                let us = best(&mut block, revealed, &|st| reveal(st, slots - 1));
                report(
                    &format!("reveal_and_drive{record}"),
                    us,
                    gas(signed[slots - 1].1.clone()),
                );
                let silent: Step = &|st| {
                    forced(st);
                    advance_stock_deadline(st, id, relayer);
                    pass_stock_deadline(st, id);
                };
                let advance = AdvanceGameDeadlineV1::new(id);
                let us = best(&mut block, silent, &|st| {
                    advance.clone().execute(relayer, st).unwrap();
                });
                report(&format!("advance_and_drive{record}"), us, gas(advance));
            }

            let settle = |block: &mut crate::state::StateBlock<'_>, step: &str, id: Hash| {
                let sealed = after(block, nothing, |st| get(st, &id).unwrap());
                let (proof, outcome) =
                    crate::execution_proofs::derive_stock_settlement_v1(&sealed).unwrap();
                let (ticks, legs) = (outcome.terminal_tick, outcome.winner_slots.len());
                let settlement = SettleStockSessionV1::new(id, proof, outcome);
                let us = best(block, nothing, &|st| {
                    settlement.clone().execute(relayer, st).unwrap();
                });
                report(
                    &format!("{step}_{ticks}_ticks_{legs}_winners"),
                    us,
                    gas(settlement),
                );
            };
            // Both drivers answer the last batch of the race on chain, which ends it.
            let mut st = payout_transaction(&mut block);
            let everyone = (0..count).collect::<Vec<_>>();
            resolve_forced_batch(&mut st, long.session_id, relayer, &everyone, &[]);
            // Everybody leaves the other race: the pool goes back to every driver.
            forced(&mut st);
            advance_stock_deadline(&mut st, id, relayer);
            advance_stock_deadline(&mut st, id, relayer);
            st.apply();
            settle(&mut block, "settle_refund", id);
            settle(&mut block, "settle_on_chain", long.session_id);

            // The ordinary ending, from a fresh race.
            let mut block = {
                drop(block);
                state.block(header())
            };
            let mut st = payout_transaction(&mut block);
            started_funded_stock(&mut st, relayer, b"timed race", count);
            finish.execute(relayer, &mut st).unwrap();
            st.apply();
            settle(&mut block, "settle", id);
        }
    }

    #[test]
    fn funded_races_with_successive_and_total_absence_settle_in_one_block() {
        let (state, asset, drivers, relayer) = stock_pool_state(4);
        let mut block = state.block(header());
        let mut transaction = payout_transaction(&mut block);
        let st = &mut transaction;
        let balance = |st: &StateTransaction<'_, '_>, id: &AccountId| {
            st.world
                .assets
                .get(&AssetId::of(asset.clone(), id.clone()))
                .map_or_else(Quantity::zero, |amount| amount.as_ref().clone())
        };

        // Three of four drivers disappear one after another. The driver that
        // answered every step takes the whole pool of twelve.
        let started = started_funded_stock(st, &relayer, b"funded successive absence", 4);
        let last = started.session_id;
        resolve_forced_batch(st, last, &relayer, &[0, 1], &[2]);
        resolve_forced_batch(st, last, &relayer, &[0, 1], &[]);
        resolve_forced_batch(st, last, &relayer, &[1], &[]);
        let sealed = get(st, &last).unwrap();
        assert_eq!(sealed.phase, GamePhaseV1::AwaitingProof);
        assert_eq!(
            sealed
                .forced_batches
                .iter()
                .map(|batch| batch.dnf_slots.clone())
                .collect::<Vec<_>>(),
            [vec![2, 3], vec![], vec![0]]
        );
        // A complete certificate that appears after the result was fixed changes
        // nothing, even though every original driver signed it.
        let late = joint_stock(&started, vec![1; 24]);
        assert!(
            CommitStockCheckpointV1::new(last, late, None)
                .execute(&relayer, st)
                .is_err()
        );
        assert_eq!(get(st, &last).unwrap(), sealed);

        // Nobody answers in the second race, so every stake goes back.
        let nobody = started_funded_stock(st, &relayer, b"funded total absence", 3).session_id;
        resolve_forced_batch(st, nobody, &relayer, &[], &[]);
        assert_eq!(get(st, &nobody).unwrap().phase, GamePhaseV1::AwaitingProof);

        let settlement = |st: &StateTransaction<'_, '_>, id: Hash| {
            let session = get(st, &id).unwrap();
            let (proof, outcome) =
                crate::execution_proofs::derive_stock_settlement_v1(&session).unwrap();
            SettleStockSessionV1::new(id, proof, outcome)
        };
        let paid = settlement(st, last);
        let refund = settlement(st, nobody);
        assert_eq!(paid.outcome.winner_slots, vec![1]);
        assert!(refund.outcome.winner_slots.is_empty());
        // One race's result never settles the other race.
        let crossed = SettleStockSessionV1::new(nobody, paid.proof.clone(), paid.outcome.clone());
        assert!(crossed.execute(&relayer, st).is_err());

        let height = st.block_height();
        paid.clone().execute(&relayer, st).unwrap();
        refund.clone().execute(&relayer, st).unwrap();
        assert_eq!(st.block_height(), height);
        let expected = [8_u32, 5 + 12 + 3, 8, 5];
        for (id, amount) in drivers.iter().zip(expected) {
            assert_eq!(balance(st, id), Quantity::from(amount));
        }
        for (id, repeated) in [(last, paid), (nobody, refund)] {
            let closed = get(st, &id).unwrap();
            assert_eq!(closed.phase, GamePhaseV1::Settled);
            assert!(closed.liability.is_zero());
            assert!(
                closed
                    .payout_claims
                    .iter()
                    .all(|claim| claim.remaining.is_zero())
            );
            assert!(balance(st, &closed.custody).is_zero());
            validate_restored_game_history(&closed).unwrap();
            assert!(repeated.execute(&relayer, st).is_err());
            assert_eq!(get(st, &id).unwrap(), closed);
        }
        assert!(balance(st, &relayer).is_zero());
    }

    #[test]
    fn paid_blocks_cannot_close_a_dispute_step_before_its_minimum_time() {
        with_stock_state(|st, relayer| {
            fn tick(st: &mut StateTransaction<'_, '_>, height: u64, time: u64) {
                st._curr_block = BlockHeader::new(height.try_into().unwrap(), None, None, time, 0);
            }
            let session_id = started_stock(st, relayer);
            let advance = |st: &mut StateTransaction<'_, '_>| {
                AdvanceGameDeadlineV1::new(session_id).execute(relayer, st)
            };
            let opened = st.block_unix_timestamp_ms();
            challenge_stock(st, session_id, 1, relayer);
            let row = get(st, &session_id).unwrap();
            assert_eq!(row.deadline_ms, opened + GAME_CHECKPOINT_WINDOW_MS_V1);
            // A rival buys a thousand blocks, or waits without any block.
            tick(st, row.deadline_height + 1000, row.deadline_ms);
            assert!(advance(st).is_err());
            tick(st, row.deadline_height, row.deadline_ms + 1);
            assert!(advance(st).is_err());
            assert_eq!(get(st, &session_id).unwrap(), row);
            tick(st, row.deadline_height + 1, row.deadline_ms + 1);
            advance(st).unwrap();

            // Slot 1 commits at once and rushes the chain past the block deadline.
            let row = get(st, &session_id).unwrap();
            assert_eq!(row.phase, GamePhaseV1::ForcedCommit);
            let first = commit_stock(st, session_id, 1, relayer).1;
            tick(st, row.deadline_height + 1000, row.deadline_ms);
            assert!(advance(st).is_err());
            let second = commit_stock(st, session_id, 0, relayer).1;

            let row = get(st, &session_id).unwrap();
            assert_eq!(row.phase, GamePhaseV1::ForcedReveal);
            first.execute(relayer, st).unwrap();
            tick(st, row.deadline_height + 1, row.deadline_ms + 1);
            assert!(second.clone().execute(relayer, st).is_err());
            tick(st, row.deadline_height + 1000, row.deadline_ms);
            assert!(advance(st).is_err());
            second.execute(relayer, st).unwrap();
            let row = get(st, &session_id).unwrap();
            assert_eq!((row.phase, row.epoch), (GamePhaseV1::ForcedCommit, 1));
            assert!(row.participants.iter().all(|p| p.dnf_at_tick.is_none()));
        });
    }

    #[test]
    fn an_early_challenge_cannot_beat_a_jointly_signed_race() {
        const RACE: &[u8] =
            include_bytes!("../../../../iroha_core_privacy/tests/fixtures/stock/tokyo.controls");
        with_stock_state(|st, relayer| {
            let session_id = started_stock(st, relayer);
            let started = get(st, &session_id).unwrap();
            let early = joint_stock(&started, RACE[..60].to_vec());
            let finish = joint_stock(&started, RACE.to_vec());
            assert!(finish.checkpoint.terminal);

            // Slot 1 challenges at once, while both cars still drive. It answers
            // each on-chain step and waits for slot 0 to miss one.
            challenge_stock(st, session_id, 1, relayer);
            advance_stock_deadline(st, session_id, relayer);
            let (_, reveal) = commit_stock(st, session_id, 1, relayer);
            advance_stock_deadline(st, session_id, relayer);
            reveal.execute(relayer, st).unwrap();
            let disputed = get(st, &session_id).unwrap();
            assert_eq!(disputed.phase, GamePhaseV1::ForcedReveal);

            // The selected history already covers these six controls.
            let publish = |st: &mut StateTransaction<'_, '_>, signed: &SignedStockCheckpointV1| {
                CommitStockCheckpointV1::new(session_id, signed.clone(), None).execute(relayer, st)
            };
            let mut forged = early.clone();
            forged.signatures[0] = forged.signatures[1].clone();
            assert!(publish(st, &forged).is_err());
            assert_eq!(get(st, &session_id).unwrap(), disputed);
            publish(st, &early).unwrap();
            let resumed = get(st, &session_id).unwrap();
            assert_eq!(resumed.phase, GamePhaseV1::Playing);
            assert_eq!((resumed.next_tick, resumed.epoch), (30, 0));
            assert!(resumed.input_commitments.iter().all(Option::is_none));
            assert!(resumed.input_reveals.iter().all(Option::is_none));
            assert!(resumed.forced_batches.is_empty());
            validate_restored_game_history(&resumed).unwrap();

            // An older certificate cannot restart another dispute.
            challenge_stock(st, session_id, 1, relayer);
            advance_stock_deadline(st, session_id, relayer);
            assert!(publish(st, &early).is_err());

            // The finished race is published late, and still decides the pool.
            commit_stock(st, session_id, 1, relayer);
            publish(st, &finish).unwrap();
            let sealed = get(st, &session_id).unwrap();
            assert_eq!(sealed.phase, GamePhaseV1::AwaitingProof);
            assert!(sealed.participants.iter().all(|p| p.dnf_at_tick.is_none()));
            let (proof, outcome) =
                crate::execution_proofs::derive_stock_settlement_v1(&sealed).unwrap();
            assert_eq!(outcome.winner_slots, vec![1]);
            SettleStockSessionV1::new(session_id, proof, outcome)
                .execute(relayer, st)
                .unwrap();
            validate_restored_game_history(&get(st, &session_id).unwrap()).unwrap();
        });
    }

    #[test]
    fn a_dispute_ends_with_the_batch_that_finishes_the_race() {
        const RACE: &[u8] =
            include_bytes!("../../../../iroha_core_privacy/tests/fixtures/stock/tokyo.controls");
        with_stock_state(|st, relayer| {
            let session_id = started_stock(st, relayer);
            let started = get(st, &session_id).unwrap();
            assert!(!started.simulation_state.is_empty());
            let open = joint_stock(&started, RACE[..RACE.len() - 24].to_vec());
            assert!(!open.checkpoint.terminal);
            CommitStockCheckpointV1::new(session_id, open, None)
                .execute(relayer, st)
                .unwrap();
            let published = get(st, &session_id).unwrap();
            assert_ne!(published.simulation_state, started.simulation_state);
            validate_restored_game_history(&published).unwrap();
            // The remaining seconds go through the chain. Both drivers answer every
            // step, so only the finish can end the dispute.
            for _ in 0..20 {
                resolve_forced_batch(st, session_id, relayer, &[0, 1], &[]);
                if get(st, &session_id).unwrap().phase == GamePhaseV1::AwaitingProof {
                    break;
                }
            }
            let sealed = get(st, &session_id).unwrap();
            assert_eq!(sealed.phase, GamePhaseV1::AwaitingProof);
            assert!(sealed.next_tick < sealed.manifest.max_ticks);
            assert!(sealed.participants.iter().all(|p| p.dnf_at_tick.is_none()));

            // A restart replays the race. It refuses a record with any other state.
            for state in [
                &started.simulation_state,
                &published.simulation_state,
                &vec![],
            ] {
                let mut altered = sealed.clone();
                altered.simulation_state.clone_from(state);
                assert!(validate_restored_game_history(&altered).is_err());
            }

            let (proof, outcome) =
                crate::execution_proofs::derive_stock_settlement_v1(&sealed).unwrap();
            assert_eq!(outcome.terminal_tick, sealed.next_tick);
            // The fee follows the declared race. A shorter one is refused.
            let mut shorter = outcome.clone();
            shorter.terminal_tick -= 12;
            let mut statement = proof.clone();
            statement.statement.outcome_hash =
                game_message_hash_v1(&sealed.network_id, "session-outcome", &shorter);
            let error = SettleStockSessionV1::new(session_id, statement, shorter)
                .execute(relayer, st)
                .unwrap_err();
            assert!(error.to_string().contains("shorter race"), "{error}");
            assert_eq!(get(st, &session_id).unwrap(), sealed);
            SettleStockSessionV1::new(session_id, proof, outcome)
                .execute(relayer, st)
                .unwrap();
            validate_restored_game_history(&get(st, &session_id).unwrap()).unwrap();
        });
    }

    #[test]
    fn a_resolved_dispute_step_is_final_and_repeats_do_not_change_the_record() {
        with_stock_state(|st, relayer| {
            let session_id = started_stock(st, relayer);
            let old = joint_stock(&get(st, &session_id).unwrap(), vec![1; 24]);
            challenge_stock(st, session_id, 0, relayer);
            advance_stock_deadline(st, session_id, relayer);
            let (commit, first) = commit_stock(st, session_id, 0, relayer);
            let pending = get(st, &session_id).unwrap();
            assert!(commit.execute(relayer, st).is_err());
            assert_eq!(get(st, &session_id).unwrap(), pending);
            let (_, second) = commit_stock(st, session_id, 1, relayer);
            first.clone().execute(relayer, st).unwrap();
            let revealed = get(st, &session_id).unwrap();
            assert_eq!(revealed.phase, GamePhaseV1::ForcedReveal);
            assert!(first.execute(relayer, st).is_err());
            assert_eq!(get(st, &session_id).unwrap(), revealed);
            second.execute(relayer, st).unwrap();
            let resolved = get(st, &session_id).unwrap();
            assert_eq!((resolved.epoch, resolved.next_tick), (1, 6));
            assert!(
                CommitStockCheckpointV1::new(session_id, old, None)
                    .execute(relayer, st)
                    .is_err()
            );
            // Both drivers can resume live play after the resolved step.
            let resumed = joint_stock(&resolved, vec![1; 36]);
            let resume = CommitStockCheckpointV1::new(session_id, resumed, None);
            resume.clone().execute(relayer, st).unwrap();
            let session = get(st, &session_id).unwrap();
            assert_eq!(session.phase, GamePhaseV1::Playing);
            assert_eq!((session.epoch, session.next_tick), (1, 18));
            assert!(resume.execute(relayer, st).is_err());
            assert_eq!(get(st, &session_id).unwrap(), session);
            validate_restored_game_history(&session).unwrap();
        });
    }

    #[test]
    fn restrictions_cannot_stop_an_admitted_stock_race() {
        use crate::runtime::obligations::{LiveObligations, Step, step};
        with_stock_state(|st, relayer| {
            let session_id = started_stock(st, relayer);
            let claim: iroha_data_model::isi::InstructionBox =
                ClaimGamePayoutV1::new(session_id, 0, relayer.clone(), Quantity::one()).into();
            let advance: iroha_data_model::isi::InstructionBox =
                AdvanceGameDeadlineV1::new(session_id).into();
            let mut probe = get(st, &session_id).unwrap();
            probe.phase = GamePhaseV1::ForcedCommit;
            seed_session(st, probe.clone());
            assert_eq!(LiveObligations::of(&st.world), LiveObligations::default());
            probe.liability = Quantity::one();
            seed_session(st, probe.clone());
            assert_eq!(
                LiveObligations::of(&st.world),
                LiveObligations::with_stock(1, 0)
            );
            let template = stock_session();
            let steps: [iroha_data_model::isi::InstructionBox; 4] = [
                advance.clone(),
                StartGameSessionV1::new(session_id).into(),
                ExpireGameSessionV1::new(session_id).into(),
                ChallengeGameSessionV1 {
                    session_id,
                    epoch: 0,
                    slot: 0,
                    signature: Signature::from_bytes(&[]),
                }
                .into(),
            ];
            assert!(
                steps
                    .iter()
                    .all(|i| step(i, &st.world) == Some(Step::Complete))
            );
            assert_eq!(step(&claim, &st.world), None);
            let open: iroha_data_model::isi::InstructionBox = OpenGameSessionV1::new(
                Hash::new(b"another race"),
                template.manifest,
                template.asset_definition,
                Quantity::zero(),
                10,
            )
            .into();
            let missing: iroha_data_model::isi::InstructionBox =
                AdvanceGameDeadlineV1::new(Hash::new(b"another race")).into();
            assert_eq!(step(&open, &st.world), None);
            assert_eq!(step(&missing, &st.world), None);

            // The result closes the race for good. Only its award remains.
            probe.phase = GamePhaseV1::Settled;
            seed_session(st, probe);
            assert_eq!(
                LiveObligations::of(&st.world),
                LiveObligations::with_stock(0, 1)
            );
            assert_eq!(step(&claim, &st.world), Some(Step::Complete));
            assert_eq!(step(&advance, &st.world), None);
        });
    }

    #[test]
    fn joint_checkpoint_rejects_missing_duplicate_wrong_domain_and_stale_signature() {
        let mut session = fixture();
        let valid = signed_checkpoint(&session, 6, false);
        validate_checkpoint(&session, &valid).unwrap();
        let mut missing = valid.clone();
        missing.signatures.pop();
        assert!(validate_checkpoint(&session, &missing).is_err());
        let mut duplicate = valid.clone();
        duplicate.signatures[1] = duplicate.signatures[0].clone();
        assert!(validate_checkpoint(&session, &duplicate).is_err());
        let mut wrong = valid.clone();
        wrong.signatures[0].signature = Signature::new(
            key(0).private_key(),
            game_message_hash_v1(&session.network_id, "challenge", &wrong.checkpoint).as_ref(),
        );
        assert!(validate_checkpoint(&session, &wrong).is_err());
        session.epoch = 1;
        assert!(validate_checkpoint(&session, &valid).is_err());
        session.epoch = 0;
        session.next_tick = 12;
        assert!(validate_checkpoint(&session, &valid).is_err());
    }
    #[test]
    fn certified_input_frontier_cannot_be_discarded_after_reveal() {
        let state = state();
        let mut block = state.block(header());
        let mut st = block.transaction();
        let mut session = fixture();
        let checkpoint = signed_checkpoint(&session, 0, false);
        let mut frontier = GameCommitmentSetV1 {
            session_id: session.session_id,
            epoch: 0,
            start_tick: 0,
            parent_transcript_root: checkpoint.checkpoint.transcript_root,
            commitments: vec![Hash::new(b"a"), Hash::new(b"b")],
            signatures: vec![],
        };
        let digest = game_commitment_set_hash_v1(&session.network_id, &frontier);
        frontier.signatures = (0..2)
            .map(|slot| GameSlotSignatureV1 {
                slot,
                signature: Signature::new(key(slot).private_key(), digest.as_ref()),
            })
            .collect();
        session.pending_certificate = Some(frontier.clone());
        session.checkpoint = Some(checkpoint.clone());
        seed_session(&mut st, session.clone());
        let authority = AccountId::new(key(20).public_key().clone());
        assert!(
            CommitGameCheckpointV1 {
                session_id: session.session_id,
                checkpoint: checkpoint.clone().try_into().unwrap(),
                frontier: None
            }
            .execute(&authority, &mut st)
            .is_err()
        );
        assert_eq!(
            get(&st, &session.session_id).unwrap().pending_certificate,
            Some(frontier.clone())
        );
        CommitGameCheckpointV1 {
            session_id: session.session_id,
            checkpoint: checkpoint.clone().try_into().unwrap(),
            frontier: Some(frontier),
        }
        .execute(&authority, &mut st)
        .unwrap();
    }
    #[test]
    fn absent_peer_is_removed_only_by_expired_consensus_deadline_and_replay_is_deterministic() {
        let mut roots = Vec::new();
        for _ in 0..4 {
            let state = state();
            let mut block = state.block(header());
            let mut st = block.transaction();
            let mut session = fixture();
            session.phase = GamePhaseV1::ForcedReveal;
            session.deadline_height = 0;
            session.input_reveals[0] = Some([1_u8, 0].repeat(6));
            let authority = AccountId::new(key(20).public_key().clone());
            seed_session(&mut st, session.clone());
            AdvanceGameDeadlineV1 {
                session_id: session.session_id,
            }
            .execute(&authority, &mut st)
            .unwrap();
            let resolved = get(&st, &session.session_id).unwrap();
            assert_eq!(resolved.participants[0].dnf_at_tick, None);
            assert_eq!(resolved.participants[1].dnf_at_tick, Some(0));
            assert_eq!(resolved.next_tick, 6);
            assert_eq!(resolved.epoch, 1);
            assert_eq!(resolved.phase, GamePhaseV1::AwaitingProof);
            assert_eq!(resolved.forced_batches[0].dnf_slots, vec![1]);
            assert_eq!(
                resolved.forced_batches[0].inputs,
                vec![[1_u8, 0].repeat(6), vec![]]
            );
            assert!(
                AdvanceGameDeadlineV1 {
                    session_id: session.session_id
                }
                .execute(&authority, &mut st)
                .is_err()
            );
            roots.push(resolved.encode());
        }
        assert!(
            roots.windows(2).all(|pair| pair[0] == pair[1]),
            "four independent state replicas must select identical history"
        );
    }
    #[test]
    fn gameplay_key_cannot_change_wallet_or_custody_and_closed_custody_remains_reserved() {
        let state = state();
        let mut block = state.block(header());
        let mut st = block.transaction();
        let session = fixture();
        seed_session(&mut st, session.clone());
        assert!(retained_game_account(
            &st.world,
            &session.participants[0].account
        ));
        assert!(retained_game_asset(&st.world, &session.asset_definition));
        assert!(super::super::escrow::is_protocol_escrow_custody_account(
            &st,
            &session.custody
        ));
        let mut closed = session.clone();
        closed.liability = Quantity::zero();
        closed.phase = GamePhaseV1::Settled;
        seed_session(&mut st, closed);
        assert!(!retained_game_account(
            &st.world,
            &session.participants[0].account
        ));
        assert!(retained_game_account(&st.world, &session.custody));
        assert!(!retained_game_asset(&st.world, &session.asset_definition));
        assert_ne!(
            session.custody,
            game_custody_account_v1(
                &session.network_id,
                &Hash::new(b"other-session"),
                &session.asset_definition
            )
        );
    }
    #[test]
    fn challenge_is_relayable_once_but_cannot_extend_its_deadline() {
        let state = state();
        let mut block = state.block(header());
        let mut st = block.transaction();
        let session = fixture();
        seed_session(&mut st, session.clone());
        let hash = game_message_hash_v1(
            &session.network_id,
            "challenge",
            &(session.session_id, session.epoch, 0_u8),
        );
        let challenge = ChallengeGameSessionV1 {
            session_id: session.session_id,
            epoch: 0,
            slot: 0,
            signature: Signature::new(key(0).private_key(), hash.as_ref()),
        };
        let relayer = AccountId::new(key(20).public_key().clone());
        challenge.clone().execute(&relayer, &mut st).unwrap();
        let first = get(&st, &session.session_id).unwrap();
        assert_eq!(first.phase, GamePhaseV1::SelectingCheckpoint);
        // The original row layout keeps only its height deadline.
        assert_eq!(first.deadline_ms, 0);
        assert!(challenge.execute(&relayer, &mut st).is_err());
        assert_eq!(get(&st, &session.session_id).unwrap(), first);
    }
    #[test]
    fn old_checkpoint_cannot_restart_a_forced_deadline_cycle() {
        let state = state();
        let mut block = state.block(header());
        let mut st = block.transaction();
        let mut session = fixture();
        let checkpoint = signed_checkpoint(&session, 0, false);
        session.phase = GamePhaseV1::ForcedCommit;
        session.checkpoint = Some(checkpoint.clone());
        seed_session(&mut st, session.clone());
        let relayer = AccountId::new(key(20).public_key().clone());
        assert!(
            CommitGameCheckpointV1 {
                session_id: session.session_id,
                checkpoint: checkpoint.clone().try_into().unwrap(),
                frontier: None
            }
            .execute(&relayer, &mut st)
            .is_err()
        );
        assert_eq!(get(&st, &session.session_id).unwrap(), session);
    }
    #[test]
    fn join_rejects_each_unapproved_entry_term_before_any_mutation() {
        let (state, mut session, entrant) = payout_state(Quantity::from(10_u32));
        session.participants.truncate(1);
        session.liability = session.stake.clone();
        session.phase = GamePhaseV1::Lobby;
        let mut block = state.block(header());
        let mut st = payout_transaction(&mut block);
        fund_payout_fixture(&mut st, &mut session);
        st.world.take_external_events();
        let balances = st
            .world
            .assets
            .iter()
            .map(|(id, value)| (id.clone(), value.clone()))
            .collect::<Vec<_>>();
        let wallets = st
            .world
            .game_account_references
            .iter()
            .map(|(id, count)| (id.clone(), *count))
            .collect::<Vec<_>>();
        let assets = st
            .world
            .game_asset_references
            .iter()
            .map(|(id, count)| (id.clone(), *count))
            .collect::<Vec<_>>();
        let custody = st
            .world
            .game_custody_by_account
            .iter()
            .map(|(id, value)| (id.clone(), *value))
            .collect::<Vec<_>>();
        for wrong_term in 0..3 {
            let mut join = JoinGameSessionV1 {
                session_id: session.session_id,
                input_key: key(30).public_key().clone(),
                application_data: vec![0],
                resources: Vec::new(),
                invitation: None,
                expected_manifest_hash: session.manifest_hash,
                expected_asset_definition: session.asset_definition.clone(),
                expected_stake: session.stake.clone(),
            };
            match wrong_term {
                0 => join.expected_manifest_hash = Hash::new(b"endpoint-substituted-manifest"),
                1 => {
                    join.expected_asset_definition = AssetDefinitionId::derive_from_components(
                        DomainId::try_new("session", "universal").unwrap(),
                        "different_asset".parse().unwrap(),
                    )
                }
                2 => join.expected_stake = Quantity::zero(),
                _ => unreachable!(),
            }
            let error = join.execute(&entrant, &mut st).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("wallet-approved game entry terms"),
                "{error}"
            );
            assert_eq!(get(&st, &session.session_id).unwrap(), session);
            assert_eq!(
                st.world
                    .assets
                    .iter()
                    .map(|(id, value)| (id.clone(), value.clone()))
                    .collect::<Vec<_>>(),
                balances
            );
            assert_eq!(
                st.world
                    .game_account_references
                    .iter()
                    .map(|(id, count)| (id.clone(), *count))
                    .collect::<Vec<_>>(),
                wallets
            );
            assert_eq!(
                st.world
                    .game_asset_references
                    .iter()
                    .map(|(id, count)| (id.clone(), *count))
                    .collect::<Vec<_>>(),
                assets
            );
            assert_eq!(
                st.world
                    .game_custody_by_account
                    .iter()
                    .map(|(id, value)| (id.clone(), *value))
                    .collect::<Vec<_>>(),
                custody
            );
            assert!(st.world.take_external_events().is_empty());
        }
    }
    #[test]
    fn unqualified_proof_profile_never_debits_a_wallet() {
        if crate::execution_proofs::compiled_race_profile_v1().qualified {
            return;
        }
        let mut session = fixture();
        session.phase = GamePhaseV1::Lobby;
        let state = State::new_for_testing(
            index_world_with_policy(
                &session,
                iroha_data_model::asset::AssetBalancePolicy::Global,
            ),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(header());
        let mut st = block.transaction();
        seed_session(&mut st, session.clone());
        let authority = AccountId::new(key(20).public_key().clone());
        let error = JoinGameSessionV1 {
            session_id: session.session_id,
            input_key: key(21).public_key().clone(),
            application_data: vec![0],
            resources: Vec::new(),
            invitation: None,
            expected_manifest_hash: session.manifest_hash,
            expected_asset_definition: session.asset_definition.clone(),
            expected_stake: session.stake.clone(),
        }
        .execute(&authority, &mut st)
        .unwrap_err();
        assert!(error.to_string().contains("funding disabled"), "{error:?}");
        assert_eq!(get(&st, &session.session_id).unwrap(), session);
    }
    #[test]
    fn invitation_is_bound_to_exact_wallet_input_key_and_session() {
        let mut session = fixture();
        session.manifest.access = GameAccessV1::Invite(key(30).public_key().clone());
        let wallet = session.participants[0].account.clone();
        let input = key(0).public_key().clone();
        let digest = game_invitation_hash_v1(
            &session.network_id,
            session.session_id,
            &wallet,
            &input,
            &[0],
        );
        let signature = Signature::new(key(30).private_key(), digest.as_ref());
        validate_invitation(&session, &wallet, &input, &[0], Some(&signature)).unwrap();
        assert!(validate_invitation(&session, &wallet, &input, &[0], None).is_err());
        assert!(
            validate_invitation(
                &session,
                &session.participants[1].account,
                &input,
                &[0],
                Some(&signature)
            )
            .is_err()
        );
        assert!(
            validate_invitation(
                &session,
                &wallet,
                key(1).public_key(),
                &[0],
                Some(&signature)
            )
            .is_err()
        );
        session.session_id = Hash::new(b"another-invite-session");
        assert!(validate_invitation(&session, &wallet, &input, &[0], Some(&signature)).is_err());
    }
    #[test]
    fn removed_participant_cannot_be_excluded_from_optional_checkpoint_authority() {
        let mut session = fixture();
        session.participants[1].dnf_at_tick = Some(0);
        session.epoch = 1;
        session.next_tick = 6;
        let reduced = signed_checkpoint(&session, 6, false);
        assert_eq!(reduced.signatures.len(), 1);
        assert!(
            validate_checkpoint(&session, &reduced).is_err(),
            "active survivor must not pin an unprovable checkpoint over a departed winner"
        );
        let mut full = reduced;
        let digest = game_message_hash_v1(&session.network_id, "checkpoint", &full.checkpoint);
        full.signatures.push(GameSlotSignatureV1 {
            slot: 1,
            signature: Signature::new(key(1).private_key(), digest.as_ref()),
        });
        validate_checkpoint(&session, &full).unwrap();
    }
    #[test]
    fn authority_shrink_retains_authenticated_transcript_prefix() {
        let state = state();
        let mut block = state.block(header());
        let mut st = block.transaction();
        let mut session = fixture();
        session.phase = GamePhaseV1::ForcedReveal;
        session.deadline_height = 0;
        let checkpoint = signed_checkpoint(&session, 0, false);
        session.checkpoint = Some(checkpoint.clone());
        session.input_reveals[0] = Some([1_u8, 0].repeat(6));
        seed_session(&mut st, session.clone());
        let relayer = AccountId::new(key(20).public_key().clone());
        AdvanceGameDeadlineV1 {
            session_id: session.session_id,
        }
        .execute(&relayer, &mut st)
        .unwrap();
        let resolved = get(&st, &session.session_id).unwrap();
        assert_eq!(
            resolved.transcript_anchors,
            vec![GameTranscriptAnchorV1 {
                tick: 0,
                transcript_root: checkpoint.checkpoint.transcript_root
            }]
        );
        let mut rewritten = resolved.clone();
        rewritten.transcript_anchors.clear();
        assert_ne!(
            replay_game_dispute_root_v1(&resolved),
            replay_game_dispute_root_v1(&rewritten)
        );
    }
    #[test]
    fn arbitrary_uploaded_profile_identifiers_cannot_register() {
        let state = state();
        let mut block = state.block(header());
        let mut st = block.transaction();
        let relayer = AccountId::new(key(20).public_key().clone());
        let profile_id = Hash::new(b"uncompiled-execution-profile");
        assert!(
            RegisterExecutionProofProfileV1 { profile_id }
                .execute(&relayer, &mut st)
                .is_err()
        );
        assert!(st.world.execution_proof_profiles.get(&profile_id).is_none());
    }
    #[test]
    fn expired_lobby_refunds_exact_stake_once_and_closed_custody_cannot_be_spent() {
        use iroha_data_model::{
            asset::{Asset, AssetBalancePolicy, AssetDefinition},
            domain::Domain,
            isi::{Burn, Transfer, escrow::OpenAssetEscrow},
        };
        let mut session = fixture();
        session.participants.truncate(1);
        session.liability = Quantity::one();
        session.phase = GamePhaseV1::Lobby;
        session.deadline_height = 0;
        let wallet = session.participants[0].account.clone();
        let definition = AssetDefinition::numeric(
            session.asset_definition.clone(),
            "Game stake".to_owned(),
            AssetBalancePolicy::Global,
            None,
        )
        .build(&wallet);
        let world = World::with_assets(
            [Domain::new(DomainId::try_new("session", "universal").unwrap()).build(&wallet)],
            [Account::new(wallet.clone()).build(&wallet)],
            [definition],
            [Asset::new(
                AssetId::of(session.asset_definition.clone(), wallet.clone()),
                Quantity::from(5_u32),
            )],
            [],
        );
        // Exercise custody refusal after ordinary account admission is configured.
        let mut parameters = crate::state::parameter_cell_block_for_testing(&world)
            .expect("funded component parameter fixture");
        crate::state::set_parameter_cell_for_testing(
            &mut parameters,
            crate::sumeragi::test_chain::crypto_fixture_policy()
                .into_parameter()
                .expect("canonical fixture crypto policy"),
            world.sccp_committee_generations.allocation_budget(),
        )
        .expect("install original fixture crypto policy");
        parameters.commit();
        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(header());
        let mut st = block.transaction_for_fastpq_testing(Hash::new(b"native-game-refund-call"));
        session.network_id = *st.network_id();
        session.custody = game_custody_account_v1(
            &session.network_id,
            &session.session_id,
            &session.asset_definition,
        );
        let (id, value) = Account::new(session.custody.clone())
            .build(&wallet)
            .into_key_value();
        st.world.accounts.insert(id, value);
        let custody_asset = AssetId::of(session.asset_definition.clone(), session.custody.clone());
        super::super::asset::isi::seed_numeric_asset_balance_for_test(
            &mut st.world,
            &custody_asset,
            &Quantity::one(),
        )
        .unwrap();
        seed_session(&mut st, session.clone());
        st.tx_call_hash = Some(Hash::new(b"native-game-refund-call"));
        ExpireGameSessionV1 {
            session_id: session.session_id,
        }
        .execute(&wallet, &mut st)
        .unwrap();
        let wallet_asset = AssetId::of(session.asset_definition.clone(), wallet.clone());
        assert_eq!(
            st.world.assets.get(&wallet_asset).unwrap().as_ref(),
            &Quantity::from(6_u32)
        );
        assert!(
            st.world
                .assets
                .get(&custody_asset)
                .is_none_or(|amount| amount.as_ref().is_zero())
        );
        assert_eq!(
            get(&st, &session.session_id).unwrap().phase,
            GamePhaseV1::Cancelled
        );
        assert!(
            ExpireGameSessionV1 {
                session_id: session.session_id
            }
            .execute(&wallet, &mut st)
            .is_err()
        );
        // Corrupt the fixture directly: every ordinary custody credit is now rejected.
        let (id, value) = Asset::new(custody_asset.clone(), Quantity::one()).into_key_value();
        st.world.assets.insert(id, value);
        let error = Transfer::asset_quantity(custody_asset.clone(), Quantity::one(), wallet)
            .execute(&session.custody, &mut st)
            .unwrap_err();
        assert!(error.to_string().contains("custody"), "{error}");
        let error = Burn::asset_quantity(Quantity::one(), custody_asset.clone())
            .execute(&session.custody, &mut st)
            .unwrap_err();
        assert!(error.to_string().contains("custody"), "{error}");
        let escrow_id = iroha_data_model::escrow::EscrowId::new(Hash::new(b"game-custody-bypass"));
        let error =
            OpenAssetEscrow::new(escrow_id, session.asset_definition.clone(), Quantity::one())
                .execute(&session.custody, &mut st)
                .unwrap_err();
        assert!(error.to_string().contains("custody"), "{error}");
        assert!(st.world.asset_escrows.get(&escrow_id).is_none());
        assert_eq!(
            st.world.assets.get(&custody_asset).unwrap().as_ref(),
            &Quantity::one(),
            "every rejected debit must retain the entire unexpected residual balance"
        );
    }
    #[test]
    fn free_sessions_register_manifest_join_and_start_with_adapter_defined_genesis() {
        use iroha_data_model::domain::Domain;
        let fixture = fixture();
        let first = fixture.participants[0].account.clone();
        let second = fixture.participants[1].account.clone();
        let world = World::with_assets(
            [Domain::new(DomainId::try_new("session", "universal").unwrap()).build(&first)],
            [
                Account::new(first.clone()).build(&first),
                Account::new(second.clone()).build(&second),
            ],
            [],
            [],
            [],
        );
        let state = State::new_for_testing(
            world,
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(header());
        let mut st = block.transaction();
        let mut manifest = fixture.manifest.clone();
        manifest.payout_policy = GamePayoutPolicyV1::NoPayout;
        OpenGameSessionV1 {
            session_id: fixture.session_id,
            manifest: manifest.clone(),
            asset_definition: fixture.asset_definition.clone(),
            stake: Quantity::zero(),
            join_deadline_height: 10,
        }
        .execute(&first, &mut st)
        .unwrap();
        let opened = get(&st, &fixture.session_id).unwrap();
        for forbidden_authority in [
            opened.custody.clone(),
            AccountId::new(key(7).public_key().clone()),
        ] {
            assert!(
                JoinGameSessionV1 {
                    session_id: fixture.session_id,
                    input_key: key(7).public_key().clone(),
                    application_data: vec![0],
                    resources: Vec::new(),
                    invitation: None,
                    expected_manifest_hash: opened.manifest_hash,
                    expected_asset_definition: opened.asset_definition.clone(),
                    expected_stake: opened.stake.clone(),
                }
                .execute(&forbidden_authority, &mut st)
                .is_err(),
                "free enrollment must reject custody and absent account authorities"
            );
            assert_eq!(get(&st, &fixture.session_id).unwrap(), opened);
        }
        JoinGameSessionV1 {
            session_id: fixture.session_id,
            input_key: key(0).public_key().clone(),
            application_data: vec![0],
            resources: Vec::new(),
            invitation: None,
            expected_manifest_hash: opened.manifest_hash,
            expected_asset_definition: opened.asset_definition.clone(),
            expected_stake: opened.stake.clone(),
        }
        .execute(&first, &mut st)
        .unwrap();
        assert!(
            JoinGameSessionV1 {
                session_id: fixture.session_id,
                input_key: key(0).public_key().clone(),
                application_data: vec![0],
                resources: Vec::new(),
                invitation: None,
                expected_manifest_hash: opened.manifest_hash,
                expected_asset_definition: opened.asset_definition.clone(),
                expected_stake: opened.stake.clone(),
            }
            .execute(&first, &mut st)
            .is_err()
        );
        JoinGameSessionV1 {
            session_id: fixture.session_id,
            input_key: key(1).public_key().clone(),
            application_data: vec![1],
            resources: Vec::new(),
            invitation: None,
            expected_manifest_hash: opened.manifest_hash,
            expected_asset_definition: opened.asset_definition.clone(),
            expected_stake: opened.stake.clone(),
        }
        .execute(&second, &mut st)
        .unwrap();
        StartGameSessionV1 {
            session_id: fixture.session_id,
        }
        .execute(&first, &mut st)
        .unwrap();
        let session = get(&st, &fixture.session_id).unwrap();
        assert_eq!(session.phase, GamePhaseV1::Playing);
        assert!(session.liability.is_zero());
        assert_eq!(session.participants.len(), 2);
        assert_eq!(
            session.manifest_hash,
            game_message_hash_v1(st.network_id(), "session-manifest", &manifest)
        );
        let checkpoint = session.checkpoint.unwrap();
        assert_eq!(checkpoint.checkpoint.tick, 0);
        assert!(checkpoint.signatures.is_empty());
        assert_eq!(
            checkpoint.checkpoint.state_root,
            crate::execution_proofs::initial_game_state_root_v1(st.network_id(), &manifest, 2)
                .unwrap()
        );
        assert_eq!(
            checkpoint.checkpoint.transcript_root,
            game_message_hash_v1(
                st.network_id(),
                "input-transcript",
                &GameTranscriptV1 {
                    batches: vec![],
                    dnf_events: vec![]
                }
            )
        );
        assert!(
            st.world
                .execution_proof_profiles
                .get(&manifest.profile_id)
                .is_some()
        );
        assert!(
            st.world.assets.iter().next().is_none(),
            "free session never mints or debits a stake balance"
        );
    }
    #[test]
    fn opaque_input_reveals_require_adapter_validity_and_exact_retained_commitment() {
        let state = state();
        let mut block = state.block(header());
        let mut st = block.transaction();
        let mut session = fixture();
        session.phase = GamePhaseV1::ForcedReveal;
        let reveal = GameInputRevealV1 {
            session_id: session.session_id,
            epoch: 0,
            start_tick: 0,
            slot: 0,
            payload: [1_u8, 0].repeat(6),
            salt: Hash::new(b"input-salt"),
        };
        let relayer = AccountId::new(key(20).public_key().clone());
        // A matching commitment alone cannot authorize a different batch.
        for (epoch, start_tick) in [(1, 0), (0, 1)] {
            let future = GameInputRevealV1 {
                epoch,
                start_tick,
                ..reveal.clone()
            };
            session.input_commitments[0] =
                Some(game_input_commitment_v1(&session.network_id, &future));
            seed_session(&mut st, session.clone());
            assert!(
                RevealGameInputsV1 { reveal: future }
                    .execute(&relayer, &mut st)
                    .is_err()
            );
            assert_eq!(get(&st, &session.session_id).unwrap(), session);
        }
        session.input_commitments[0] = Some(game_input_commitment_v1(&session.network_id, &reveal));
        seed_session(&mut st, session.clone());
        let mut substituted = reveal.clone();
        substituted.payload[0] = 2;
        assert!(
            RevealGameInputsV1 {
                reveal: substituted
            }
            .execute(&relayer, &mut st)
            .is_err()
        );
        let mut malformed = reveal.clone();
        malformed.payload[0] = 255;
        assert!(
            RevealGameInputsV1 { reveal: malformed }
                .execute(&relayer, &mut st)
                .is_err()
        );
        assert_eq!(get(&st, &session.session_id).unwrap(), session);
        RevealGameInputsV1 {
            reveal: reveal.clone(),
        }
        .execute(&relayer, &mut st)
        .unwrap();
        assert_eq!(
            get(&st, &session.session_id).unwrap().input_reveals[0],
            Some(reveal.payload)
        );
    }
    #[test]
    fn exact_refunds_preserve_unrestricted_twenty_eight_digit_stakes() {
        let stake: Quantity = "0.1234567890123456789012345678".parse().unwrap();
        let pool = stake
            .checked_add(&stake)
            .unwrap()
            .checked_add(&stake)
            .unwrap();
        let amounts = refund_amounts(&stake, &pool, 3).unwrap();
        assert_eq!(amounts, vec![stake.clone(); 3]);
        assert_eq!(
            amounts
                .iter()
                .try_fold(Quantity::zero(), |sum, value| sum.checked_add(value))
                .unwrap(),
            pool
        );
        assert!(refund_amounts(&stake, &pool, 2).is_err());
        assert!(refund_amounts(&stake, &pool, 4).is_err());
    }
    #[test]
    fn tied_payouts_conserve_pool_and_assign_one_extra_unit_per_ordered_winner() {
        let pool: Quantity = "1".parse().unwrap();
        let amounts = winner_amounts(&pool, 3, 2).unwrap();
        assert_eq!(
            amounts,
            vec![
                "0.34".parse().unwrap(),
                "0.33".parse().unwrap(),
                "0.33".parse().unwrap()
            ]
        );
        let fine = winner_amounts(&pool, 3, MAX_DECIMAL_SCALE).unwrap();
        assert_eq!(fine[0], "0.3333333333333333333333333334".parse().unwrap());
        assert_eq!(fine[2], "0.3333333333333333333333333333".parse().unwrap());
        assert_eq!(
            fine.iter()
                .try_fold(Quantity::zero(), |sum, value| sum.checked_add(value))
                .unwrap(),
            pool
        );
        assert!(winner_amounts(&pool, 0, 2).is_err());
        assert!(winner_amounts(&pool, 3, MAX_DECIMAL_SCALE + 1).is_err());
        assert!(winner_amounts(&"0.001".parse().unwrap(), 3, 2).is_err());
        for count in [3, 7] {
            for scale in [0, 2, MAX_DECIMAL_SCALE] {
                let quantum = Quantity::try_from_numeric(Numeric::new(1_u32, scale)).unwrap();
                for pool in [
                    Quantity::one(),
                    Quantity::from(5_u32),
                    Quantity::from(22_u32),
                ] {
                    let amounts = winner_amounts(&pool, count, scale).unwrap();
                    assert_eq!(
                        amounts
                            .iter()
                            .try_fold(Quantity::zero(), |sum, amount| sum.checked_add(amount))
                            .unwrap(),
                        pool,
                    );
                    let gap = amounts
                        .iter()
                        .max()
                        .unwrap()
                        .checked_sub(amounts.iter().min().unwrap())
                        .unwrap();
                    assert!(
                        gap <= quantum,
                        "every tied prize differs by at most one frozen unit"
                    );
                    assert!(
                        amounts.windows(2).all(|pair| pair[0] >= pair[1]),
                        "residual units follow permanent slot order"
                    );
                }
            }
        }
        assert_eq!(
            winner_amounts(&"1".parse().unwrap(), 7, 2).unwrap(),
            vec![
                "0.15".parse().unwrap(),
                "0.15".parse().unwrap(),
                "0.14".parse().unwrap(),
                "0.14".parse().unwrap(),
                "0.14".parse().unwrap(),
                "0.14".parse().unwrap(),
                "0.14".parse().unwrap()
            ]
        );
    }
    #[test]
    fn custody_admission_rejects_stakes_with_unrepresentable_fractional_winnings() {
        let stake: Quantity = format!("1{}", "0".repeat(150)).parse().unwrap();
        assert!(validate_payout_capacity(&stake, 8, MAX_DECIMAL_SCALE).is_err());
        assert!(validate_payout_capacity(&Quantity::one(), 32, MAX_DECIMAL_SCALE).is_ok());
        let tiny: Quantity = "0.0000000000000000000000000001".parse().unwrap();
        assert!(validate_payout_capacity(&tiny, 32, MAX_DECIMAL_SCALE).is_ok());
    }
    #[test]
    fn session_record_retains_payout_precision_and_receipt_in_canonical_roundtrip() {
        use norito::codec::Decode;
        let mut session = fixture();
        session.verification_id = Some(Hash::new(b"verified-execution-reference"));
        session.terminal_at_height = Some(123);
        let session: GameSessionRecordV1 = session.try_into().unwrap();
        crate::private_settlement::global_state::tests::assert_private_settlement_frame_v1(
            &session,
            "iroha_data_model::game::GameSessionRecordV1",
        );
        let bytes = session.encode();
        let decoded = GameSessionRecordV1::decode(&mut bytes.as_slice()).unwrap();
        assert_eq!(decoded, session);
    }
    #[test]
    fn compact_verification_reference_is_idempotent_and_queryable_without_proof_duplication() {
        use crate::prelude::ValidSingularQuery;
        use iroha_data_model::execution_proofs::ExecutionPublicInputsV1;
        let state = state();
        let mut block = state.block(header());
        let mut st = block.transaction();
        let session = fixture();
        // This tests receipt storage only; the public instruction verifies before calling it.
        let proof = ExecutionProofEnvelopeV1 {
            version: 1,
            profile_id: session.profile_id,
            statement: ExecutionPublicInputsV1 {
                network_id: *st.network_id(),
                session_id: session.session_id,
                manifest_hash: session.manifest_hash,
                roster_hash: session.roster_hash,
                transcript_root: Hash::new(b"receipt-test-transcript"),
                dispute_root: session.dispute_root,
                outcome_hash: Hash::new(b"receipt-test-outcome"),
            },
            proof_bytes: vec![1, 2, 3],
        };
        let id = retain_execution_verification(&mut st, &proof);
        let receipt = iroha_data_model::query::game::FindExecutionProofVerificationById {
            verification_id: id,
        }
        .execute(&st)
        .unwrap();
        assert_eq!(receipt.proof_hash, Hash::new(proof.encode()));
        assert_eq!(receipt.verified_at_height, st.block_height());
        assert_eq!(
            receipt.statement_hash,
            game_message_hash_v1(st.network_id(), "execution-statement", &proof.statement)
        );
        let mut alternative = proof.clone();
        alternative.proof_bytes.push(4);
        assert_eq!(retain_execution_verification(&mut st, &alternative), id);
        assert_eq!(
            st.world.execution_proof_verifications.get(&id),
            Some(&receipt)
        );
        assert_eq!(st.world.execution_proof_verifications.iter().count(), 1);
    }
    #[test]
    fn game_retention_counters_preserve_overlapping_sessions_and_permanent_custody() {
        let state = state();
        let mut block = state.block(header());
        let mut st = block.transaction();
        let mut first = fixture();
        let mut second = first.clone();
        second.session_id = Hash::new(b"second-outstanding-session");
        second.custody = game_custody_account_v1(
            &second.network_id,
            &second.session_id,
            &second.asset_definition,
        );
        seed_session(&mut st, first.clone());
        seed_session(&mut st, second.clone());
        assert_eq!(
            st.world
                .game_account_references
                .get(&first.participants[0].account),
            Some(&2)
        );
        assert_eq!(
            st.world.game_asset_references.get(&first.asset_definition),
            Some(&2)
        );
        first.liability = Quantity::zero();
        first.phase = GamePhaseV1::Settled;
        seed_session(&mut st, first.clone());
        assert_eq!(
            st.world
                .game_account_references
                .get(&first.participants[0].account),
            Some(&1)
        );
        second.liability = Quantity::zero();
        second.phase = GamePhaseV1::Settled;
        seed_session(&mut st, second.clone());
        assert!(
            st.world
                .game_account_references
                .get(&first.participants[0].account)
                .is_none()
        );
        assert!(
            st.world
                .game_asset_references
                .get(&first.asset_definition)
                .is_none()
        );
        assert_eq!(st.world.game_custody_by_account.iter().count(), 2);
        assert!(retained_game_account(&st.world, &first.custody));
        assert!(retained_game_account(&st.world, &second.custody));
    }
    fn index_world(session: &ReplayGameSessionV1) -> World {
        index_world_with_policy(session, iroha_data_model::asset::AssetBalancePolicy::Global)
    }
    #[test]
    fn full_wsv_hash_covers_game_awards_assets_receipts_and_nft_reserves() {
        use iroha_data_model::nft_market::{NftCustodyPurposeV1, NftCustodyRecordV1};

        let session = fixture();
        let world = || {
            let mut world = index_world(&session);
            world.game_sessions = [(session.session_id, session.clone().try_into().unwrap())]
                .into_iter()
                .collect();
            world
        };
        let hash = |world| {
            let mut state = State::new_for_testing(
                World::default(),
                Kura::blank_kura_for_testing(),
                LiveQueryStore::start_test(),
            );
            // Deliberately mutate the raw committed surface after fixture startup: this test
            // checks that corruption changes the checkpoint, not that restore admits it.
            state.world = world;
            crate::snapshot::canonical_state_snapshot_hash(&state)
                .expect("stable valid fixture snapshot")
        };
        let baseline = hash(world());
        assert_eq!(
            baseline,
            hash(world()),
            "local filesystem paths are excluded"
        );

        let mut changed = world();
        let mut award = session.clone();
        award.payout_claims.push(GamePayoutClaimV1 {
            slot: 0,
            amount: Quantity::one(),
            remaining: Quantity::one(),
        });
        changed.game_sessions = [(session.session_id, award.try_into().unwrap())]
            .into_iter()
            .collect();
        assert_ne!(
            baseline,
            hash(changed),
            "claim entitlement must affect the full WSV hash"
        );

        let mut reserve = session.clone();
        reserve.liability = Quantity::from(3_u32);
        let mut changed = index_world(&reserve);
        changed.game_sessions = [(session.session_id, session.clone().try_into().unwrap())]
            .into_iter()
            .collect();
        assert_ne!(
            baseline,
            hash(changed),
            "independent custody balance changes must be visible"
        );

        let mut changed = world();
        changed.execution_proof_verifications = [(
            Hash::new(b"receipt"),
            ExecutionProofVerificationV1 {
                profile_id: session.profile_id,
                statement_hash: Hash::new(b"statement"),
                proof_hash: Hash::new(b"canonical-proof"),
                verified_at_height: 1,
            },
        )]
        .into_iter()
        .collect();
        assert_ne!(
            baseline,
            hash(changed),
            "proof receipts must affect the full WSV hash"
        );

        let mut changed = world();
        changed.nft_custody_records = [(
            session.custody.clone(),
            NftCustodyRecordV1 {
                version: 1,
                network_id: session.network_id,
                reservation_id: session.session_id,
                purpose: NftCustodyPurposeV1::GameWager,
                nft_id: "skin$session.universal".parse().unwrap(),
                custody: session.custody.clone(),
                original_owner: session.participants[0].account.clone(),
                metadata_hash: Hash::new(b"immutable-skin"),
                released_to: None,
            },
        )]
        .into_iter()
        .collect();
        assert_ne!(
            baseline,
            hash(changed),
            "retained NFT reservations must affect the full WSV hash"
        );
    }
    fn index_world_with_policy(
        session: &ReplayGameSessionV1,
        policy: iroha_data_model::asset::AssetBalancePolicy,
    ) -> World {
        use iroha_data_model::{
            asset::{Asset, AssetDefinition},
            domain::Domain,
        };
        let owner = &session.participants[0].account;
        World::with_assets(
            [Domain::new(DomainId::try_new("session", "universal").unwrap()).build(owner)],
            session
                .participants
                .iter()
                .map(|participant| Account::new(participant.account.clone()).build(owner))
                .chain(std::iter::once(
                    Account::new(session.custody.clone()).build(owner),
                )),
            [AssetDefinition::numeric(
                session.asset_definition.clone(),
                "Game index asset".to_owned(),
                policy,
                Some(DomainId::try_new("session", "universal").unwrap()),
            )
            .build(owner)],
            if policy == iroha_data_model::asset::AssetBalancePolicy::Global {
                vec![Asset::new(
                    AssetId::of(session.asset_definition.clone(), session.custody.clone()),
                    session.liability.clone(),
                )]
            } else {
                Vec::new()
            },
            [],
        )
    }
    #[test]
    fn scoped_stakes_are_rejected_at_creation_join_and_restore() {
        let session = fixture();
        let mut world = index_world_with_policy(
            &session,
            iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted,
        );
        world.game_sessions = [(session.session_id, session.clone().try_into().unwrap())]
            .into_iter()
            .collect();
        assert!(
            world
                .rebuild_game_session_indexes()
                .unwrap_err()
                .contains("globally scoped")
        );
        let state = State::new_for_testing(
            index_world_with_policy(
                &session,
                iroha_data_model::asset::AssetBalancePolicy::DataspaceRestricted,
            ),
            Kura::blank_kura_for_testing(),
            LiveQueryStore::start_test(),
        );
        let mut block = state.block(header());
        let mut st = block.transaction();
        let owner = &session.participants[0].account;
        let error = OpenGameSessionV1::new(
            session.session_id,
            session.manifest.clone(),
            session.asset_definition.clone(),
            Quantity::one(),
            10,
        )
        .execute(owner, &mut st)
        .unwrap_err();
        assert!(error.to_string().contains("globally scoped"), "{error}");
        assert!(st.world.game_sessions.get(&session.session_id).is_none());
        seed_session(&mut st, session.clone());
        let error = JoinGameSessionV1 {
            session_id: session.session_id,
            input_key: key(3).public_key().clone(),
            application_data: vec![3],
            resources: Vec::new(),
            invitation: None,
            expected_manifest_hash: session.manifest_hash,
            expected_asset_definition: session.asset_definition.clone(),
            expected_stake: session.stake.clone(),
        }
        .execute(owner, &mut st)
        .unwrap_err();
        assert!(error.to_string().contains("globally scoped"), "{error}");
        assert_eq!(get(&st, &session.session_id).unwrap(), session);
    }
    #[test]
    fn only_exact_native_entry_funding_can_credit_reserved_custody() {
        use iroha_data_model::isi::{Mint, Transfer};
        let (state, mut session, entrant) = payout_state(Quantity::from(10_u32));
        session.participants.truncate(1);
        session.liability = Quantity::one();
        session.phase = GamePhaseV1::Lobby;
        let owner = session.participants[0].account.clone();
        let mut block = state.block(header());
        let mut st = payout_transaction(&mut block);
        fund_payout_fixture(&mut st, &mut session);
        let source = AssetId::of(session.asset_definition.clone(), owner.clone());
        let custody_asset = AssetId::of(session.asset_definition.clone(), session.custody.clone());
        Transfer::asset_quantity(source.clone(), Quantity::one(), entrant.clone())
            .execute(&owner, &mut st)
            .unwrap();
        for error in [
            Transfer::asset_quantity(source.clone(), Quantity::one(), session.custody.clone())
                .execute(&owner, &mut st)
                .unwrap_err(),
            Mint::asset_quantity(Quantity::one(), custody_asset.clone())
                .execute(&owner, &mut st)
                .unwrap_err(),
            st.world
                .precheck_numeric_asset_credit_exact(&custody_asset, &Quantity::one())
                .unwrap_err(),
        ] {
            assert!(error.to_string().contains("custody"), "{error}");
        }
        assert_eq!(
            st.world.assets.get(&custody_asset).unwrap().as_ref(),
            &Quantity::one()
        );
        assert_eq!(
            st.world.assets.get(&source).unwrap().as_ref(),
            &Quantity::from(9_u32)
        );
        // This internal capability test exercises admission's exact transfer;
        // the public Join qualification gate is never disabled.
        assert!(
            super::super::asset::isi::execute_verified_game_movement(
                &mut st,
                VerifiedGameMovement {
                    session_id: session.session_id,
                    authority: entrant.clone(),
                    purpose: VerifiedGameMovementPurpose::Funding,
                    legs: vec![(
                        AssetId::of(session.asset_definition.clone(), entrant.clone()),
                        custody_asset.clone(),
                        Quantity::one()
                    )],
                }
            )
            .unwrap()
        );
        assert_eq!(
            st.world.assets.get(&custody_asset).unwrap().as_ref(),
            &Quantity::from(2_u32)
        );
        session.participants.push(GameParticipantV1 {
            account: entrant,
            input_key: key(30).public_key().clone(),
            application_data: vec![0],
            dnf_at_tick: None,
        });
        session.liability = Quantity::from(2_u32);
        save(&mut st, session).unwrap();
    }
    #[test]
    fn prefunded_custody_cannot_be_adopted_by_a_new_session() {
        let (state, mut session, _) = payout_state(Quantity::from(10_u32));
        let owner = session.participants[0].account.clone();
        let mut block = state.block(header());
        let mut st = block.transaction();
        session.network_id = *st.network_id();
        session.custody = game_custody_account_v1(
            st.network_id(),
            &session.session_id,
            &session.asset_definition,
        );
        let (id, value) = Account::new(session.custody.clone())
            .build(&owner)
            .into_key_value();
        st.world.accounts.insert(id, value);
        super::super::asset::isi::seed_numeric_asset_balance_for_test(
            &mut st.world,
            &AssetId::of(session.asset_definition.clone(), session.custody),
            &Quantity::one(),
        )
        .unwrap();
        let error = OpenGameSessionV1::new(
            session.session_id,
            session.manifest,
            session.asset_definition,
            Quantity::one(),
            10,
        )
        .execute(&owner, &mut st)
        .unwrap_err();
        assert!(error.to_string().contains("must be empty"), "{error}");
        assert!(st.world.game_sessions.get(&session.session_id).is_none());
    }
    #[test]
    fn skipped_game_indexes_rebuild_from_authoritative_records_and_reject_wrong_custody() {
        let session = fixture();
        let mut world = index_world(&session);
        world.game_sessions = [(session.session_id, session.clone().try_into().unwrap())]
            .into_iter()
            .collect();
        world.rebuild_game_session_indexes().unwrap();
        assert_eq!(
            world.game_custody_by_account.view().get(&session.custody),
            Some(&session.session_id)
        );
        assert_eq!(
            world
                .game_account_references
                .view()
                .get(&session.participants[0].account),
            Some(&1)
        );
        assert_eq!(
            world
                .game_asset_references
                .view()
                .get(&session.asset_definition),
            Some(&1)
        );
        let mut altered = session.clone();
        altered.custody = session.participants[0].account.clone();
        world.game_sessions = [(session.session_id, altered.try_into().unwrap())]
            .into_iter()
            .collect();
        assert!(world.rebuild_game_session_indexes().is_err());
    }
    #[test]
    fn restore_rejects_phase_impossible_rosters_even_with_recomputed_commitments() {
        for case in 0..3 {
            let mut session = fixture();
            session.stake = Quantity::zero();
            session.liability = Quantity::zero();
            match case {
                0 => session.participants.truncate(1),
                1 => {
                    session.phase = GamePhaseV1::Lobby;
                    session.manifest.max_participants = 8;
                    session.participants = (0..9_u8)
                        .map(|slot| GameParticipantV1 {
                            account: AccountId::new(key(slot + 40).public_key().clone()),
                            input_key: key(slot + 60).public_key().clone(),
                            application_data: vec![slot % 6],
                            dnf_at_tick: None,
                        })
                        .collect();
                }
                _ => {
                    session.phase = GamePhaseV1::Cancelled;
                    session.terminal_at_height = Some(1);
                }
            }
            refresh_fixture_admission(&mut session);
            GameAdmissionBodyV1::from_replay_session(&session)
                .validate()
                .unwrap();
            let mut world = index_world(&session);
            world.game_sessions = [(session.session_id, session.try_into().unwrap())]
                .into_iter()
                .collect();
            let error = world.rebuild_game_session_indexes().unwrap_err();
            assert!(
                error.contains("roster is impossible"),
                "case {case}: {error}"
            );
        }
    }
    #[test]
    fn restore_rejects_missing_custody_and_retained_wallets() {
        let session = fixture();
        for missing in [&session.custody, &session.participants[1].account] {
            let mut world = index_world(&session);
            world.game_sessions = [(session.session_id, session.clone().try_into().unwrap())]
                .into_iter()
                .collect();
            world.rebuild_game_session_indexes().unwrap();
            let surviving = world
                .accounts
                .view()
                .iter()
                .filter(|(id, _)| *id != missing)
                .map(|(id, value)| (id.clone(), value.clone()))
                .collect::<Vec<_>>();
            world.accounts = surviving.into_iter().collect();
            assert!(world.rebuild_game_session_indexes().is_err());
            assert_eq!(
                world
                    .game_account_references
                    .view()
                    .get(&session.participants[1].account),
                Some(&1)
            );
        }
    }
    #[test]
    fn outstanding_claims_rebuild_exact_reserves_and_reject_award_mutation() {
        let mut session = fixture();
        session.phase = GamePhaseV1::Settled;
        session.terminal_at_height = Some(1);
        session.result = Some(GameOutcomeV1 {
            terminal_tick: 5400,
            winner_slots: vec![0, 1],
            result: Vec::new(),
        });
        session.payout_claims = (0..2)
            .map(|slot| GamePayoutClaimV1 {
                slot,
                amount: Quantity::one(),
                remaining: Quantity::one(),
            })
            .collect();
        let mut world = index_world(&session);
        world.game_sessions = [(session.session_id, session.clone().try_into().unwrap())]
            .into_iter()
            .collect();
        world.rebuild_game_session_indexes().unwrap();
        assert_eq!(
            world
                .game_asset_references
                .view()
                .get(&session.asset_definition),
            Some(&1)
        );
        session.payout_claims[0].remaining = Quantity::zero();
        session.liability = Quantity::one();
        world.assets = [iroha_data_model::asset::Asset::new(
            AssetId::of(session.asset_definition.clone(), session.custody.clone()),
            session.liability.clone(),
        )
        .into_key_value()]
        .into_iter()
        .collect();

        world.game_sessions = [(session.session_id, session.clone().try_into().unwrap())]
            .into_iter()
            .collect();
        world.rebuild_game_session_indexes().unwrap();
        assert!(
            world
                .game_account_references
                .view()
                .get(&session.participants[0].account)
                .is_none()
        );
        assert_eq!(
            world
                .game_account_references
                .view()
                .get(&session.participants[1].account),
            Some(&1)
        );
        for mutation in 0..5 {
            let mut altered = session.clone();
            match mutation {
                0 => altered.payout_claims[0].amount = Quantity::from(2_u32),
                1 => altered.payout_claims[1].remaining = Quantity::from(2_u32),
                2 => altered.payout_claims[1].slot = 0,
                3 => altered.liability = Quantity::zero(),
                4 => altered.result = None,
                _ => unreachable!(),
            }
            world.game_sessions = [(altered.session_id, altered.try_into().unwrap())]
                .into_iter()
                .collect();
            assert!(world.rebuild_game_session_indexes().is_err());
            assert_eq!(
                world
                    .game_account_references
                    .view()
                    .get(&session.participants[1].account),
                Some(&1)
            );
            assert_eq!(
                world
                    .game_asset_references
                    .view()
                    .get(&session.asset_definition),
                Some(&1)
            );
        }
    }
    #[test]
    fn restored_game_indexes_reject_bad_liabilities_and_duplicate_authorities_atomically() {
        let valid = fixture();
        let mut world = index_world(&valid);
        world.game_sessions = [(valid.session_id, valid.clone().try_into().unwrap())]
            .into_iter()
            .collect();
        world.rebuild_game_session_indexes().unwrap();

        let mut variants = Vec::new();
        for mutation in 0..5 {
            let mut altered = valid.clone();
            match mutation {
                0 => altered.roster_hash = Hash::new(b"wrong immutable admission"),
                1 => altered.manifest_hash = Hash::new(b"wrong manifest"),
                2 => altered.terminal_at_height = Some(1),
                3 => altered.participants[0].application_data = vec![255],
                _ => {
                    altered.phase = GamePhaseV1::Cancelled;
                    altered.terminal_at_height = Some(0);
                }
            }
            variants.push(altered);
        }
        let mut altered = valid.clone();
        altered.liability = Quantity::one();
        variants.push(altered);
        let mut altered = valid.clone();
        altered.phase = GamePhaseV1::Settled;
        variants.push(altered);
        let mut altered = valid.clone();
        altered.participants[1].account = altered.participants[0].account.clone();
        variants.push(altered);
        let mut altered = valid.clone();
        altered.participants[1].input_key = altered.participants[0].input_key.clone();
        variants.push(altered);
        let mut altered = valid.clone();
        altered.stake = Quantity::zero();
        altered.liability = Quantity::zero();
        altered.participants[1].input_key = altered.participants[0].input_key.clone();
        variants.push(altered);
        let mut altered = valid.clone();
        altered.participants[0].account = altered.custody.clone();
        variants.push(altered);
        let mut altered = valid.clone();
        altered.payout_scale = MAX_DECIMAL_SCALE + 1;
        variants.push(altered);

        for altered in variants {
            world.game_sessions = [(altered.session_id, altered.try_into().unwrap())]
                .into_iter()
                .collect();
            assert!(world.rebuild_game_session_indexes().is_err());
            assert_eq!(
                world
                    .game_account_references
                    .view()
                    .get(&valid.participants[0].account),
                Some(&1),
                "a rejected rebuild must preserve the previous complete index"
            );
            assert_eq!(
                world.game_custody_by_account.view().get(&valid.custody),
                Some(&valid.session_id)
            );
        }
        let mut closed = valid.clone();
        closed.liability = Quantity::zero();
        closed.phase = GamePhaseV1::Settled;
        closed.terminal_at_height = Some(1);
        closed.result = Some(GameOutcomeV1 {
            terminal_tick: 5400,
            winner_slots: vec![0],
            result: Vec::new(),
        });
        closed.payout_claims = vec![GamePayoutClaimV1 {
            slot: 0,
            amount: Quantity::from(2_u32),
            remaining: Quantity::zero(),
        }];
        world.assets = mv::storage::Storage::default();
        world.game_sessions = [(closed.session_id, closed.try_into().unwrap())]
            .into_iter()
            .collect();
        world.rebuild_game_session_indexes().unwrap();
        assert!(world.game_account_references.view().iter().next().is_none());
        assert!(world.game_asset_references.view().iter().next().is_none());
        assert_eq!(
            world.game_custody_by_account.view().get(&valid.custody),
            Some(&valid.session_id)
        );
    }
    #[test]
    fn the_reserve_of_a_private_pool_never_becomes_game_custody() {
        let state = state();
        let mut block = state.block(header());
        let mut st = block.transaction();
        let session = fixture();
        crate::smartcontracts::isi::asset::isi::back_privacy_pool_for_test(
            &mut st,
            AssetId::of(session.asset_definition.clone(), session.custody.clone()),
        );
        let error = update_session_indexes(&mut st, &session).unwrap_err();
        assert!(error.to_string().contains("private pool"), "{error}");
        assert!(
            st.world
                .game_custody_by_account
                .get(&session.custody)
                .is_none()
        );
    }
    #[test]
    fn game_retention_overflow_does_not_partially_publish_custody_or_references() {
        let state = state();
        let mut block = state.block(header());
        let mut st = block.transaction();
        let session = fixture();
        st.world
            .game_account_references
            .insert(session.participants[1].account.clone(), u32::MAX);
        assert!(update_session_indexes(&mut st, &session).is_err());
        assert!(
            st.world
                .game_custody_by_account
                .get(&session.custody)
                .is_none()
        );
        assert!(
            st.world
                .game_asset_references
                .get(&session.asset_definition)
                .is_none()
        );
        assert!(
            st.world
                .game_account_references
                .get(&session.participants[0].account)
                .is_none()
        );
        assert_eq!(
            st.world
                .game_account_references
                .get(&session.participants[1].account),
            Some(&u32::MAX)
        );
        st.world
            .game_account_references
            .remove(session.participants[1].account.clone());
        seed_session(&mut st, session.clone());
        st.world
            .game_asset_references
            .remove(session.asset_definition.clone());
        let mut closed = session.clone();
        closed.phase = GamePhaseV1::Settled;
        closed.terminal_at_height = Some(1);
        closed.result = Some(GameOutcomeV1 {
            terminal_tick: 5400,
            winner_slots: vec![0],
            result: vec![],
        });
        closed.payout_claims = vec![GamePayoutClaimV1 {
            slot: 0,
            amount: Quantity::from(2_u32),
            remaining: Quantity::zero(),
        }];
        closed.liability = Quantity::zero();
        assert!(update_session_indexes(&mut st, &closed).is_err());
        assert_eq!(
            st.world
                .game_account_references
                .get(&session.participants[0].account),
            Some(&1),
            "asset reference underflow must not partially release retained wallets"
        );
    }
}
