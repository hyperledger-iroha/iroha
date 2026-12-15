//! Native Stock entry points used by permissionless builders and wallet-owned review.
//! Source selection and finalized ledger authentication belong to the caller.
use iroha_core_privacy::execution_proofs;
use iroha_data_model::{
    execution_proofs::ExecutionProofEnvelopeV1,
    game::{GameOutcomeV1, GamePayoutPolicyV1, GameSessionRecordV1, game_winner_amounts_v1},
};
use iroha_primitives::numeric::Quantity;
use napi::bindgen_prelude::Uint8Array;
use napi_derive::napi;
use norito::codec::{Decode, Encode};

use super::{hash_literal, invalid, network_guard};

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
    let session: GameSessionRecordV1 = norito::json::from_str(&record_json)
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

fn source(bytes: &[u8]) -> napi::Result<GameSessionRecordV1> {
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
    if session.phase != GamePhaseV1::Settled {
        return Err(invalid("Stock claim requires a settled session"));
    }
    execution_proofs::validate_retained_stock_history_v1(&session)
        .map_err(|error| invalid(error.to_string()))?;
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
        Some((approved, transaction_hash)),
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
    receipt: Option<(Uint8Array, Uint8Array)>,
) -> napi::Result<String> {
    use iroha_wallet::stock::{StockFinalityPolicyV1, StockPositionV1};
    let _network = network_guard(network_prefix)?;
    let network = crate::parse_transaction_network_id_bytes(network.as_ref())?;
    let session = crate::parse_hash_value(
        norito::json::Value::String(session_id.clone()),
        "Stock session",
    )?;
    if hash_literal(&session)? != session_id {
        return Err(invalid("noncanonical Stock session"));
    }
    let previous = if previous_height.is_empty() && previous_digest.is_empty() {
        None
    } else {
        let height = previous_height
            .parse::<u64>()
            .map_err(|_| invalid("invalid Stock prior height"))?;
        if height < 2 || height.to_string() != previous_height {
            return Err(invalid("noncanonical Stock prior height"));
        }
        let digest = previous_digest
            .as_ref()
            .try_into()
            .map_err(|_| invalid("invalid Stock prior digest"))?;
        Some(StockPositionV1 { height, digest })
    };
    let source = if let Some((approved, expected)) = receipt {
        let hash = iroha_crypto::Hash::from_marked_bytes(
            expected
                .as_ref()
                .try_into()
                .map_err(|_| invalid("invalid Stock transaction hash width"))?,
        )
        .ok_or_else(|| invalid("invalid Stock transaction hash"))?;
        StockFinalityPolicyV1::verify_receipt(
            policy.as_ref(),
            approved.as_ref(),
            evidence.as_ref(),
            network,
            session,
            previous.ok_or_else(|| invalid("missing Stock approval position"))?,
            iroha_crypto::HashOf::from_untyped_unchecked(hash),
        )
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
