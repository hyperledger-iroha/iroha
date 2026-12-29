//! Native Stock entry points used by permissionless builders and wallet-owned review.
//! Source selection and finalized ledger authentication belong to the caller.
#[path = "stock_history.rs"]
mod history;
pub use history::{
    JsStockEvidencePartsV1, JsStockHistoryV1, advance_stock_history_v1,
    clear_stock_history_review_v1, create_stock_history_v1, fork_stock_history_v1,
    receipt_stock_history_v1, review_stock_history_v1, split_stock_evidence_v1,
};

use iroha_core_privacy::execution_proofs;
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::transaction::TransactionEntrypoint;
use iroha_data_model::{
    execution_proofs::ExecutionProofEnvelopeV1,
    game::{GameOutcomeV1, GamePayoutPolicyV1, ReplayGameSessionV1, game_winner_amounts_v1},
};
use iroha_primitives::numeric::Quantity;
use iroha_wallet::stock::{
    StockDeploymentPolicyV1, StockFinalityPolicyV1, StockPositionV1, StockSourceV1,
};
use napi::bindgen_prelude::Uint8Array;
use napi_derive::napi;
use norito::codec::{Decode, Encode};

use super::{hash_literal, invalid, network_guard};

fn stock_policy_guard(policy: &[u8], prefix: f64) -> napi::Result<super::ChainDiscriminantGuard> {
    let prefix = iroha_js_codec::checked_network_prefix(prefix).map_err(super::codec_to_napi)?;
    StockDeploymentPolicyV1::check_network_prefix(policy, prefix)
        .map_err(|error| invalid(error.to_string()))?;
    Ok(super::ChainDiscriminantGuard::enter(prefix))
}

/// Authenticate a locally pinned public NPoS policy for the release check.
/// This checks the signed root and key assignments only. A reader must
/// still replay every decision and both frames at each later election.
#[napi(js_name = "verifyStockPqBeaconPolicyV1")]
pub fn verify_stock_pq_beacon_policy_v1(
    policy: Uint8Array,
    network: Uint8Array,
    prefix: f64,
) -> napi::Result<bool> {
    use iroha_data_model::{
        block::decode_framed_signed_block, parameter::system::ConsensusMode,
        sumeragi::epoch::BeaconEpochBindingV1, sumeragi_finality::authenticated_genesis,
    };
    let _guard = stock_policy_guard(&policy, prefix)?;
    let network = crate::parse_transaction_network_id_bytes(&network)?;
    let pins = StockDeploymentPolicyV1::decode_frame(&policy)
        .map_err(|_| invalid("invalid Stock deployment"))?;
    if pins.network != network || !matches!(pins, StockDeploymentPolicyV1::Strict(_)) {
        return Err(invalid("expected the pinned strict Stock network"));
    }
    pins.checked_parts()
        .map_err(|_| invalid("invalid strict Stock trust anchors"))?;
    let genesis =
        decode_framed_signed_block(&pins.genesis).map_err(|_| invalid("invalid Stock genesis"))?;
    let epoch = authenticated_genesis(&genesis)
        .map_err(|_| invalid("unauthenticated Stock genesis"))?
        .into_parts()
        .0;
    Ok(epoch.mode == ConsensusMode::Npos
        && epoch.authorization.beacon == BeaconEpochBindingV1::PqV1)
}

fn canonical<T: Decode + Encode>(bytes: &[u8], limit: usize) -> napi::Result<T> {
    if bytes.is_empty() || bytes.len() > limit {
        return Err(invalid("Stock input size is outside its wire bound"));
    }
    let mut cursor = bytes;
    let value = T::decode(&mut cursor).map_err(|_| invalid("invalid Stock Norito input"))?;
    if !cursor.is_empty() || value.encode() != bytes {
        return Err(invalid("noncanonical Stock Norito input"));
    }
    Ok(value)
}

/// Translate the raw Torii projection without a JavaScript number round-trip.
/// The result is candidate data only. It does not authenticate a chain head.
#[napi(js_name = "canonicalStockSessionV1")]
pub fn canonical_stock_session_v1(
    record_json: String,
    network_prefix: f64,
) -> napi::Result<Uint8Array> {
    let _network = network_guard(network_prefix)?;
    if record_json.is_empty() || record_json.len() > 8 * 1024 * 1024 {
        return Err(invalid("Stock session JSON is outside its wire bound"));
    }
    let session: ReplayGameSessionV1 = norito::json::from_str(&record_json)
        .map_err(|_| invalid("invalid Torii game session JSON"))?;
    if session.profile_id != iroha_data_model::game::stock_replay_profile_id_v1()
        || session.manifest.application_id
            != iroha_data_model::game::stock::stock_application_id_v1()
        || session.manifest.profile_id != session.profile_id
    {
        return Err(invalid("unexpected Stock session profile"));
    }
    let bytes = session.encode();
    if bytes.len() > 4 * 1024 * 1024 {
        return Err(invalid("Stock session exceeds its wire bound"));
    }
    Ok(Uint8Array::from(bytes))
}

fn source(bytes: &[u8]) -> napi::Result<ReplayGameSessionV1> {
    canonical(bytes, 4 * 1024 * 1024)
}

#[derive(norito::derive::JsonSerialize)]
struct Proposal {
    proof_envelope_hex: String,
    outcome_hex: String,
}

/// Build a proposal solely from the canonical public record.
#[napi(js_name = "deriveStockSettlementV1")]
pub fn derive_stock_settlement_v1(
    session_record_bytes: Uint8Array,
    network_prefix: f64,
) -> napi::Result<String> {
    let _network = network_guard(network_prefix)?;
    let session = source(session_record_bytes.as_ref())?;
    let (proof, outcome) = execution_proofs::derive_stock_settlement_v1(&session)
        .map_err(|error| invalid(error.to_string()))?;
    norito::json::to_json(&Proposal {
        proof_envelope_hex: hex::encode(proof.encode()),
        outcome_hex: hex::encode(outcome.encode()),
    })
    .map_err(|error| invalid(error.to_string()))
}

#[derive(norito::derive::JsonSerialize)]
struct Entrant {
    account: String,
    amount: String,
}

#[derive(norito::derive::JsonSerialize)]
struct Receipt {
    verified: bool,
    network_id: String,
    application_id: String,
    session_id: String,
    profile_id: String,
    manifest_hash: String,
    roster_hash: String,
    dispute_root: String,
    transcript_root: String,
    outcome_hash: String,
    source_digest_hex: String,
    revision: String,
    next_tick: u32,
    terminal_tick: u32,
    winner_slots: Vec<u8>,
    payout_policy: String,
    asset_definition: String,
    stake: String,
    payout_scale: u32,
    liability: String,
    entrants: Vec<Entrant>,
}

/// Verify the exact proposal against the wallet-selected source and return the
/// same slot-ordered awards used by the ledger, including every zero amount.
#[napi(js_name = "verifyStockSettlementV1")]
pub fn verify_stock_settlement_v1(
    session_record_bytes: Uint8Array,
    proof_envelope_bytes: Uint8Array,
    outcome_bytes: Uint8Array,
    network_prefix: f64,
) -> napi::Result<String> {
    let _network = network_guard(network_prefix)?;
    let session = source(session_record_bytes.as_ref())?;
    let proof: ExecutionProofEnvelopeV1 = canonical(proof_envelope_bytes.as_ref(), 1024)?;
    let outcome: GameOutcomeV1 = canonical(outcome_bytes.as_ref(), 65_536)?;
    execution_proofs::verify_stock_settlement_v1(&session, &proof, &outcome)
        .map_err(|error| invalid(error.to_string()))?;
    let mut awards = vec![Quantity::zero(); session.participants.len()];
    if outcome.winner_slots.is_empty() {
        awards.fill(session.stake.clone());
    } else {
        let amounts = game_winner_amounts_v1(
            &session.liability,
            outcome.winner_slots.len(),
            session.payout_scale,
        )
        .map_err(invalid)?;
        for (&slot, amount) in outcome.winner_slots.iter().zip(amounts) {
            awards[usize::from(slot)] = amount;
        }
    }
    let entrants = session
        .participants
        .iter()
        .zip(awards)
        .map(|(participant, amount)| Entrant {
            account: participant.account.to_string(),
            amount: amount.to_string(),
        })
        .collect();
    norito::json::to_json(&Receipt {
        verified: true,
        network_id: session.network_id.to_string(),
        application_id: hash_literal(&session.manifest.application_id)?,
        session_id: hash_literal(&session.session_id)?,
        profile_id: hash_literal(&session.profile_id)?,
        manifest_hash: hash_literal(&session.manifest_hash)?,
        roster_hash: hash_literal(&session.roster_hash)?,
        dispute_root: hash_literal(&session.dispute_root)?,
        transcript_root: hash_literal(&proof.statement.transcript_root)?,
        outcome_hash: hash_literal(&proof.statement.outcome_hash)?,
        source_digest_hex: hex::encode(&proof.proof_bytes[4..]),
        revision: session.revision.to_string(),
        next_tick: session.next_tick,
        terminal_tick: outcome.terminal_tick,
        winner_slots: outcome.winner_slots,
        payout_policy: match session.manifest.payout_policy {
            GamePayoutPolicyV1::NoPayout => "no_payout",
            GamePayoutPolicyV1::EqualWinnersOrRefund => "equal_winners_or_refund",
        }
        .to_owned(),
        asset_definition: session.asset_definition.to_string(),
        stake: session.stake.to_string(),
        payout_scale: session.payout_scale,
        liability: session.liability.to_string(),
        entrants,
    })
    .map_err(|error| invalid(error.to_string()))
}

#[derive(norito::derive::JsonSerialize)]
struct ClaimReceipt {
    verified: bool,
    network_id: String,
    application_id: String,
    session_id: String,
    profile_id: String,
    revision: String,
    source_digest_hex: String,
    asset_definition: String,
    payout_scale: u32,
    liability: String,
    slot: u8,
    owner: String,
    award: String,
    remaining: String,
    terminal_height: String,
}

/// Recompute the original awards and the exact remaining liability of a settled
/// session. A verified claim authorizes no transfer by itself.
#[napi(js_name = "verifyStockClaimV1")]
pub fn verify_stock_claim_v1(
    session_record_bytes: Uint8Array,
    slot: f64,
    network_prefix: f64,
) -> napi::Result<String> {
    use iroha_data_model::game::{GamePhaseV1, stock::stock_source_commitment_v1};
    let _network = network_guard(network_prefix)?;
    if !(0.0..8.0).contains(&slot) || slot.fract() != 0.0 {
        return Err(invalid("invalid Stock claim slot"));
    }
    let slot = slot as u8;
    let session = source(session_record_bytes.as_ref())?;
    match session.phase {
        GamePhaseV1::Settled => execution_proofs::validate_retained_stock_history_v1(&session)
            .map_err(|error| invalid(error.to_string()))?,
        GamePhaseV1::Cancelled => iroha_wallet::stock::validate_stock_refund_v1(&session)
            .map_err(|error| invalid(error.to_string()))?,
        _ => {
            return Err(invalid(
                "Stock claim requires a settled or refunded session",
            ));
        }
    }
    let claim = session
        .payout_claims
        .iter()
        .find(|claim| claim.slot == slot && !claim.remaining.is_zero())
        .ok_or_else(|| invalid("no unpaid award at this Stock slot"))?;
    let height = session
        .terminal_at_height
        .ok_or_else(|| invalid("missing Stock terminal height"))?;
    let owner = session
        .participants
        .get(usize::from(slot))
        .ok_or_else(|| invalid("unknown Stock slot"))?;
    norito::json::to_json(&ClaimReceipt {
        verified: true,
        network_id: session.network_id.to_string(),
        application_id: hash_literal(&session.manifest.application_id)?,
        session_id: hash_literal(&session.session_id)?,
        profile_id: hash_literal(&session.profile_id)?,
        revision: session.revision.to_string(),
        source_digest_hex: hex::encode(&stock_source_commitment_v1(&session)[4..]),
        asset_definition: session.asset_definition.to_string(),
        payout_scale: session.payout_scale,
        liability: session.liability.to_string(),
        slot,
        owner: owner.account.to_string(),
        award: claim.amount.to_string(),
        remaining: claim.remaining.to_string(),
        terminal_height: height.to_string(),
    })
    .map_err(|error| invalid(error.to_string()))
}

#[derive(norito::derive::JsonSerialize)]
struct FinalizedSource {
    network_id: String,
    session_id: String,
    height: String,
    digest_hex: String,
    creation_time_ms: String,
    record_hex: String,
}

/// Authenticate a complete Global prefix, its PQ votes, and the exact witnessed
/// State record. Policy and previous position must be held by the wallet.
#[napi(js_name = "verifyStockFinalityV1")]
pub fn verify_stock_finality_v1(
    policy: Uint8Array,
    evidence: Uint8Array,
    network: Uint8Array,
    session_id: String,
    network_prefix: f64,
    previous_height: String,
    previous_digest: Uint8Array,
) -> napi::Result<String> {
    verify_source(
        policy,
        evidence,
        network,
        session_id,
        network_prefix,
        previous_height,
        previous_digest,
        None,
    )
}

/// Authenticate a transaction and resulting liability at the exact execution block.
#[napi(js_name = "verifyStockReceiptV1")]
#[allow(clippy::too_many_arguments)]
pub fn verify_stock_receipt_v1(
    policy: Uint8Array,
    execution: Uint8Array,
    network: Uint8Array,
    session_id: String,
    network_prefix: f64,
    approval_height: String,
    approval_digest: Uint8Array,
    approved: Uint8Array,
    transaction_hash: Uint8Array,
) -> napi::Result<String> {
    verify_source(
        policy,
        execution,
        network,
        session_id,
        network_prefix,
        approval_height,
        approval_digest,
        Some((Some(approved), transaction_hash)),
    )
}

#[allow(clippy::too_many_arguments)]
fn verify_source(
    policy: Uint8Array,
    evidence: Uint8Array,
    network: Uint8Array,
    session_id: String,
    network_prefix: f64,
    previous_height: String,
    previous_digest: Uint8Array,
    receipt: Option<(Option<Uint8Array>, Uint8Array)>,
) -> napi::Result<String> {
    let _network = stock_policy_guard(policy.as_ref(), network_prefix)?;
    let network = crate::parse_transaction_network_id_bytes(network.as_ref())?;
    let session = stock_session_id(session_id)?;
    let previous = stock_position(&previous_height, &previous_digest)?;
    let source = if let Some((approved, expected)) = receipt {
        let hash = stock_transaction(&expected)?;
        if let Some(approved) = approved {
            StockFinalityPolicyV1::verify_receipt(
                policy.as_ref(),
                approved.as_ref(),
                evidence.as_ref(),
                network,
                session,
                previous.ok_or_else(|| invalid("missing Stock approval position"))?,
                hash,
            )
        } else {
            StockFinalityPolicyV1::verify_open_receipt(
                policy.as_ref(),
                evidence.as_ref(),
                network,
                session,
                previous,
                hash,
            )
        }
    } else {
        StockFinalityPolicyV1::read(
            policy.as_ref(),
            evidence.as_ref(),
            network,
            session,
            previous,
        )
    }
    .map_err(|e| invalid(format!("rejected Stock finality evidence: {e}")))?;
    finalized_source(&source)
}

fn stock_session_id(session_id: String) -> napi::Result<Hash> {
    let session = crate::parse_hash_value(
        norito::json::Value::String(session_id.clone()),
        "Stock session",
    )?;
    if hash_literal(&session)? != session_id {
        return Err(invalid("noncanonical Stock session"));
    }
    Ok(session)
}

fn stock_height(input: &str) -> napi::Result<u64> {
    let height = input
        .parse::<u64>()
        .map_err(|_| invalid("invalid Stock height"))?;
    if height < 2 || height.to_string() != input {
        return Err(invalid("noncanonical Stock height"));
    }
    Ok(height)
}

fn stock_position(height: &str, digest: &[u8]) -> napi::Result<Option<StockPositionV1>> {
    if height.is_empty() && digest.is_empty() {
        return Ok(None);
    }
    Ok(Some(StockPositionV1 {
        height: stock_height(height)?,
        digest: digest
            .try_into()
            .map_err(|_| invalid("invalid Stock prior digest"))?,
    }))
}

fn stock_transaction(bytes: &[u8]) -> napi::Result<HashOf<TransactionEntrypoint>> {
    let hash = Hash::from_marked_bytes(
        bytes
            .try_into()
            .map_err(|_| invalid("invalid Stock transaction hash width"))?,
    )
    .ok_or_else(|| invalid("invalid Stock transaction hash"))?;
    Ok(HashOf::from_untyped_unchecked(hash))
}

fn finalized_source(source: &StockSourceV1) -> napi::Result<String> {
    norito::json::to_json(&FinalizedSource {
        network_id: source.session.network_id.to_string(),
        session_id: hash_literal(&source.session.session_id)?,
        height: source.tip.height.to_string(),
        digest_hex: hex::encode(source.tip.digest),
        creation_time_ms: source.creation_time_ms.to_string(),
        record_hex: hex::encode(source.session.encode()),
    })
    .map_err(|error| invalid(error.to_string()))
}

/// Authenticate the first successful opening and its freshly witnessed ledger row.
#[napi(js_name = "verifyStockOpenReceiptV1")]
#[allow(clippy::too_many_arguments)]
pub fn verify_stock_open_receipt_v1(
    policy: Uint8Array,
    execution: Uint8Array,
    network: Uint8Array,
    session_id: String,
    network_prefix: f64,
    previous_height: String,
    previous_digest: Uint8Array,
    transaction_hash: Uint8Array,
) -> napi::Result<String> {
    verify_source(
        policy,
        execution,
        network,
        session_id,
        network_prefix,
        previous_height,
        previous_digest,
        Some((None, transaction_hash)),
    )
}

#[derive(norito::derive::JsonSerialize)]
struct LobbyEntrant {
    account: String,
    input_key_hex: String,
    car: u8,
}

#[derive(norito::derive::JsonSerialize)]
struct Lobby {
    network_id: String,
    session_id: String,
    manifest_hash: String,
    manifest_hex: String,
    asset_definition_id: String,
    stake: String,
    revision: String,
    deadline_height: String,
    phase: String,
    entrants: Vec<LobbyEntrant>,
}

/// Inspect an authenticated lobby. The signed terms and owner order are derived
/// from the retained canonical session and its registered Stock adapter.
#[napi(js_name = "inspectStockLobbyV1")]
pub fn inspect_stock_lobby_v1(
    session_record_bytes: Uint8Array,
    network_prefix: f64,
) -> napi::Result<String> {
    let _network = network_guard(network_prefix)?;
    let row = source(session_record_bytes.as_ref())?;
    iroha_wallet::stock::validate_stock_lobby_v1(&row).map_err(|e| invalid(e.to_string()))?;
    norito::json::to_json(&stock_terms(&row)?).map_err(|e| invalid(e.to_string()))
}

fn stock_terms(row: &ReplayGameSessionV1) -> napi::Result<Lobby> {
    use iroha_data_model::game::GamePhaseV1;
    let entrants = row
        .participants
        .iter()
        .map(|p| LobbyEntrant {
            account: p.account.to_string(),
            input_key_hex: hex::encode(p.input_key.to_bytes().1),
            car: p.application_data[0],
        })
        .collect();
    Ok(Lobby {
        network_id: row.network_id.to_string(),
        session_id: hash_literal(&row.session_id)?,
        manifest_hash: hash_literal(&row.manifest_hash)?,
        manifest_hex: hex::encode(row.manifest.encode()),
        asset_definition_id: row.asset_definition.to_string(),
        stake: row.stake.to_string(),
        revision: row.revision.to_string(),
        deadline_height: row.deadline_height.to_string(),
        phase: match row.phase {
            GamePhaseV1::Lobby => "lobby",
            GamePhaseV1::Playing => "playing",
            GamePhaseV1::SelectingCheckpoint => "selecting_checkpoint",
            GamePhaseV1::ForcedCommit => "forced_commit",
            GamePhaseV1::ForcedReveal => "forced_reveal",
            _ => return Err(invalid("unexpected Stock review phase")),
        }
        .to_owned(),
        entrants,
    })
}

/// What a proposed joint certificate establishes.
#[derive(norito::derive::JsonSerialize)]
struct Certificate {
    tick: u32,
    terminal: bool,
    /// Empty until the certificate is terminal, or when every driver was removed.
    winner_slots: Vec<u8>,
}

#[derive(norito::derive::JsonSerialize)]
struct RecoveryReview {
    lobby: Lobby,
    epoch: String,
    next_tick: u32,
    missing_slots: Vec<u8>,
    certificate: Option<Certificate>,
}

/// Validate the exact proposed certificate, forced-input or refund operation at a
/// wallet's authenticated tip. No unverified endpoint projection enters this review.
#[napi(js_name = "inspectStockRecoveryV1")]
pub fn inspect_stock_recovery_v1(
    session_record_bytes: Uint8Array,
    operation: String,
    instruction: Uint8Array,
    height: String,
    network_prefix: f64,
) -> napi::Result<String> {
    use iroha_data_model::game::GamePhaseV1;
    use iroha_wallet::stock::StockRecoveryV1;
    let _network = network_guard(network_prefix)?;
    let row = source(session_record_bytes.as_ref())?;
    let tip: u64 = height.parse().map_err(|_| invalid("invalid Stock tip"))?;
    if tip == 0 || tip.to_string() != height {
        return Err(invalid("invalid Stock height"));
    }
    let bytes = instruction.as_ref();
    let action = match operation.as_str() {
        "CommitStockCheckpointV1" => StockRecoveryV1::Checkpoint(canonical(bytes, 524_288)?),
        "ChallengeGameSessionV1" => StockRecoveryV1::Challenge(canonical(bytes, 8192)?),
        "CommitGameInputsV1" => StockRecoveryV1::Commit(canonical(bytes, 8192)?),
        "RevealGameInputsV1" => StockRecoveryV1::Reveal(canonical(bytes, 8192)?),
        "ExpireGameSessionV1" => StockRecoveryV1::Expire(canonical(bytes, 8192)?),
        "AdvanceGameDeadlineV1" => StockRecoveryV1::Advance(canonical(bytes, 8192)?),
        _ => return Err(invalid("unknown Stock recovery action")),
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|now| u64::try_from(now.as_millis()).ok())
        .ok_or_else(|| invalid("invalid system clock"))?;
    let next = action
        .validate(&row, tip, now)
        .map_err(|e| invalid(e.to_string()))?;
    let certificate = match (&action, &next.checkpoint) {
        (StockRecoveryV1::Checkpoint(_), Some(signed)) => Some(Certificate {
            tick: signed.checkpoint.tick,
            terminal: signed.checkpoint.terminal,
            winner_slots: iroha_wallet::stock::stock_certificate_outcome_v1(&next)
                .map_err(|e| invalid(e.to_string()))?
                .map_or_else(Vec::new, |outcome| outcome.winner_slots),
        }),
        _ => None,
    };
    let missing_slots = row
        .participants
        .iter()
        .enumerate()
        .filter_map(|(slot, p)| {
            (p.dnf_at_tick.is_none()
                && match row.phase {
                    GamePhaseV1::ForcedCommit => row.input_commitments[slot].is_none(),
                    GamePhaseV1::ForcedReveal => row.input_reveals[slot].is_none(),
                    _ => false,
                })
            .then_some(slot as u8)
        })
        .collect();
    norito::json::to_json(&RecoveryReview {
        lobby: stock_terms(&row)?,
        epoch: row.epoch.to_string(),
        next_tick: row.next_tick,
        missing_slots,
        certificate,
    })
    .map_err(|e| invalid(e.to_string()))
}

#[cfg(test)]
#[test]
fn stock_session_codec_requires_the_selected_checkpoint_shape() {
    use iroha_data_model::{
        NetworkId,
        asset::AssetDefinitionId,
        execution_proofs::RaceTrackV1,
        game::{
            GameAccessV1, GameCheckpointV1, GameManifestV1, GamePhaseV1, GameSessionRecordV1,
            SignedStockCheckpointV1, game_custody_account_v1, game_message_hash_v1,
            replay_game_dispute_root_v1, stock::stock_application_id_v1,
            stock_replay_profile_id_v1,
        },
    };
    let network_id = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new(
        b"stock-host-network",
    )));
    let session_id = Hash::new(b"stock-host-session");
    let asset_definition = AssetDefinitionId::derive_from_components(
        iroha_model_base::domain::DomainId::try_new("session", "universal").unwrap(),
        "xor".parse().unwrap(),
    );
    let profile_id = stock_replay_profile_id_v1();
    let manifest = GameManifestV1 {
        version: 1,
        application_id: stock_application_id_v1(),
        profile_id,
        application_parameters: RaceTrackV1::NeonTokyo.encode(),
        min_participants: 2,
        max_participants: 2,
        batch_ticks: 6,
        max_ticks: 8100,
        max_input_bytes: 12,
        max_participant_data_bytes: 1,
        access: GameAccessV1::Public,
        payout_policy: GamePayoutPolicyV1::EqualWinnersOrRefund,
    };
    let mut row = ReplayGameSessionV1 {
        version: 1,
        network_id,
        session_id,
        profile_id,
        manifest_hash: game_message_hash_v1(&network_id, "session-manifest", &manifest),
        manifest,
        custody: game_custody_account_v1(&network_id, &session_id, &asset_definition),
        asset_definition,
        stake: 3_u32.into(),
        payout_scale: 0,
        liability: Quantity::zero(),
        payout_claims: vec![],
        item_stakes: vec![],
        resources: vec![],
        participants: vec![],
        roster_hash: Hash::new([]),
        phase: GamePhaseV1::Lobby,
        revision: 1,
        epoch: 0,
        deadline_height: 100,
        deadline_ms: 0,
        checkpoint: None,
        simulation_state: vec![],
        pending_certificate: None,
        next_tick: 0,
        input_commitments: vec![],
        input_reveals: vec![],
        transcript_anchors: vec![],
        forced_batches: vec![],
        dispute_root: Hash::new([]),
        verification_id: None,
        terminal_at_height: None,
        result: None,
    };
    row.dispute_root = replay_game_dispute_root_v1(&row);
    let terms = inspect_stock_lobby_v1(Uint8Array::from(row.encode()), 753.0).unwrap();
    let terms: norito::json::Value = norito::json::from_str(&terms).unwrap();
    assert_eq!(terms["phase"].as_str(), Some("lobby"));

    // Encoding verifies the shape and profile only. Even a zero-length replay
    // must be present in the selected row's checkpoint.
    row.checkpoint = Some(SignedStockCheckpointV1 {
        checkpoint: GameCheckpointV1 {
            session_id,
            epoch: 0,
            tick: 0,
            transcript_root: Hash::new([]),
            state_root: Hash::new([]),
            terminal: false,
        },
        signatures: vec![],
        replay: vec![],
    });
    let json = {
        let _guard = network_guard(753.0).unwrap();
        norito::json::to_json(&row).unwrap()
    };
    let bytes = canonical_stock_session_v1(json, 753.0).unwrap();
    assert_eq!(source(bytes.as_ref()).unwrap(), row);
    let ordinary = GameSessionRecordV1::try_from(row).unwrap();
    assert!(source(&ordinary.encode()).is_err());
    let json = {
        let _guard = network_guard(753.0).unwrap();
        norito::json::to_json(&ordinary).unwrap()
    };
    assert!(canonical_stock_session_v1(json, 753.0).is_err());
}
