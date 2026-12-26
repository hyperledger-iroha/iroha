//! One-time executable projection of two closed, predecessor-only ballots.
//!
//! The signed donor is the archive. Its raw records stay there with the
//! original proofs and receipts. Rehearsal cannot commission or ship this
//! projection. In particular it cannot turn the old purpose into a bootstrap
//! certificate, invoke an effect or create an executable retry. Changes in
//! either image of any store require a new, independent reconciliation.

use std::collections::BTreeSet;

use iroha_core::{
    governance::parliament_anonymous::{AnonymousExecutionOutcomeV1, AnonymousExecutionV1},
    state::GovernanceProposalStatus,
};
use iroha_data_model::governance::{
    anonymous_ballot::{
        AnonymousGovernanceAttemptV1, ParliamentCredentialRecordV1,
        checked_anonymous_governance_attempt_id_v1,
    },
    types::{GovernanceAttemptStatusV1, GovernanceStageV1, ProposalContentId, ProposalKind},
};
use norito::{
    codec::encode_adaptive_into,
    json::{self, JsonDeserialize, JsonKeyCodec, Map, Value},
};
use sha2::{Digest, Sha256};

#[cfg(test)]
#[path = "parliament/tests.rs"]
mod tests;

type Checked<T> = Result<T, u32>;
const EMPTY: &str = r#"{"revert":{},"blocks":{}}"#;

/// These four stores must be projected together, before any rekeying.
pub(super) const FIELDS: [&str; 4] = [
    "parliament_anonymous_attempts",
    "parliament_anonymous_boards",
    "parliament_anonymous_registrations",
    "governance_proposals",
];

// SHA-256 over each complete stored JSON token, including every storage key,
// signature, board entry, assignment and undo image. The two original cuts
// use identical images. Never derive these pins from a proposed successor.
const PINS: [&str; 4] = [
    "fce275d2e98a2db63e9a56cfd40ceee830b2bdc5e778ca90bef0b0399e920ff8",
    "f60b8a4ba3221dd25166fd74796273204c0bc458cfb9dd4bb990a4b18d773ef2",
    "735f21184b5065aeecfabc045c9b9fe180fb79844d2bfee14e14ce6648b2f7fc",
    "abb65d2d356a99075466fa9deebf3597cd17586e83ce53566641275b331d5ad4",
];

// Independent historical proposal, activation and registration commitments
// from taira_parliament::{effects, records} and the archive verifier.
struct Decision {
    start: u64,
    enacted: u64,
    content: &'static str,
    proposal: &'static str,
    credentials: &'static str,
}

const DECISIONS: [Decision; 2] = [
    Decision {
        start: 17_892,
        enacted: 18_071,
        content: "1aa11c0a5a55fb03845e3c64f5eae3f2cbc31ec85e7699d6afa03a60cc96e9d4",
        proposal: "592d3ae9f7a585d195ea81a3d4004542797b67b57e78adba3b3a56f91865ef96",
        credentials: "cbad2295c1688dcda978f31bad703ce4c8e4cdc76ac44387703a8cb510260245",
    },
    Decision {
        start: 21_448,
        enacted: 21_669,
        content: "c4401ae91c2204a87e1d72b4b129bff76c618b155833fb7751f8d4fdb65cb2ce",
        proposal: "eafa2f1e2f5eeb28d3245cfa302cd7d06ba507c9537a0e83b724aed3eac3a4be",
        credentials: "4570b9f5a9005bd0cb9791cf326d4ddda660108ab5e075face8e2331bba26ec0",
    },
];

fn rows(raw: &str, count: usize) -> Checked<Map> {
    let Value::Object(mut table) = json::from_str(raw).map_err(|_| 1160u32)? else {
        return Err(1161);
    };
    let Some(Value::Object(entries)) = table.remove("blocks") else {
        return Err(1162);
    };
    if table.len() != 1
        || !matches!(table.get("revert"), Some(Value::Object(prior)) if prior.is_empty())
        || entries.len() != count
    {
        return Err(1163);
    }
    Ok(entries)
}

fn get<'a>(object: &'a Value, key: &str) -> Checked<&'a Value> {
    object.as_object().and_then(|o| o.get(key)).ok_or(1164)
}

fn typed<T: JsonDeserialize>(v: &Value) -> Checked<T> {
    json::from_value(v.clone()).map_err(|_| 1165)
}

fn purpose(binding: &Value) -> Checked<()> {
    let details = get(binding, "detail")?;
    if get(binding, "kind")?.as_str() != Some("taira_testnet")
        || details.as_object().map(Map::len) != Some(3)
    {
        return Err(1166);
    }
    for (field, expected) in [
        (
            "profile",
            "ec5b1740b172dcbc58029e47fc15c127840230bc6c606496254c3eb43646da3f",
        ),
        (
            "activation_plan",
            "8a586796b843895ea8f843f620a54543888e2f64e30481a0fbb1b5968f592a9d",
        ),
        (
            "owner_authorization",
            "1bd60c510ecfc029ad5b6d8dcbbc737323af5911f9c294923fb1ab925776a2a2",
        ),
    ] {
        let raw = get(details, field)?
            .as_array()
            .filter(|a| a.len() == 32)
            .ok_or(1167u32)?;
        let mut bytes = [0u8; 32];
        for (to, from) in bytes.iter_mut().zip(raw) {
            *to = from
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .ok_or(1167u32)?;
        }
        if hex::encode(bytes) != expected {
            return Err(1167);
        }
    }
    Ok(())
}

fn decision(id: ProposalContentId) -> Checked<usize> {
    DECISIONS
        .iter()
        .position(|d| d.content == id.to_hex())
        .ok_or(1168)
}

fn proposals(rows: Map) -> Checked<()> {
    let mut seen = BTreeSet::new();
    for (key, row) in rows {
        let id = <[u8; 32]>::decode_json_key(&key).map_err(|_| 1169u32)?;
        let d = &DECISIONS[decision(ProposalContentId::new(id))?];
        let kind: ProposalKind = typed(get(&row, "kind")?)?;
        let mut encoded = Vec::new();
        encode_adaptive_into(&kind, &mut encoded).map_err(|_| 1170u32)?;
        if !seen.insert(id)
            || typed::<GovernanceProposalStatus>(get(&row, "status")?)?
                != GovernanceProposalStatus::Enacted
            || kind.checked_fingerprint_v1().map_err(|_| 1171u32)? != id
            || hex::encode(Sha256::digest(encoded)) != d.proposal
        {
            return Err(1172);
        }
    }
    Ok(())
}

fn attempts(rows: Map) -> Checked<()> {
    for (key, row) in rows {
        let a: AnonymousGovernanceAttemptV1 = typed(get(&row, "attempt")?)?;
        let d = &DECISIONS[decision(a.proposal_content_id)?];
        let id = checked_anonymous_governance_attempt_id_v1(a.proposal_content_id, 0)
            .map_err(|_| 1173u32)?;
        let execution: AnonymousExecutionV1 = typed(get(&row, "execution")?)?;
        let binding = get(&row, "purpose")?;
        purpose(binding)?;
        let cert = get(&row, "certificate")?;
        if a.id != id
            || key != id.to_hex()
            || a.sequence != 0
            || a.stage != GovernanceStageV1::Enactment
            || a.status != GovernanceAttemptStatusV1::Enacted
            || execution.at.height != d.enacted
            || execution.at.position != 1
            || execution.outcome != AnonymousExecutionOutcomeV1::Enacted
            || get(cert, "purpose")? != binding
            || get(cert, "proposal_content_id")?.as_str() != Some(d.content)
            || get(cert, "governance_attempt_id")?.as_str() != Some(key.as_str())
            || get(cert, "body_bindings")?.as_array().map(|a| a.len()) != Some(8)
        {
            return Err(1174);
        }
    }
    Ok(())
}

fn boards(rows: Map) -> Checked<()> {
    let mut seen = BTreeSet::new();
    for board in rows.values() {
        purpose(get(board, "purpose")?)?;
        let content: ProposalContentId = typed(get(board, "proposal_content_id")?)?;
        let id = checked_anonymous_governance_attempt_id_v1(content, 0).map_err(|_| 1175u32)?;
        let context = get(get(board, "context")?, "body_context")?;
        if !seen.insert(decision(content)?)
            || get(context, "governance_attempt_id")?.as_str() != Some(id.to_hex().as_str())
            || get(board, "closure")?.is_null()
        {
            return Err(1176);
        }
    }
    Ok(())
}

fn credentials(rows: Map) -> Checked<()> {
    let mut groups = [Vec::new(), Vec::new()];
    let mut sources = BTreeSet::new();
    for value in rows.values() {
        let registration: ParliamentCredentialRecordV1 = typed(value)?;
        let source = registration.source;
        let i = DECISIONS
            .iter()
            .position(|d| (d.start..=d.enacted).contains(&source.height))
            .ok_or(1177u32)?;
        if !sources.insert((source.height, source.input_index)) {
            return Err(1178);
        }
        let mut bytes = Vec::new();
        encode_adaptive_into(&registration, &mut bytes).map_err(|_| 1179u32)?;
        groups[i].push(Sha256::digest(bytes));
    }
    for (d, mut group) in DECISIONS.iter().zip(groups) {
        group.sort_unstable();
        let mut sum = Sha256::new();
        if group.len() != 5 {
            return Err(1180);
        }
        for digest in group {
            sum.update(digest);
        }
        if hex::encode(sum.finalize()) != d.credentials {
            return Err(1181);
        }
    }
    Ok(())
}

/// Check the two historically signed cuts before constructing a projection.
/// Revisions of TON testnet's route and light client must be exactly two
/// both before and after the donor block. The proposals carry bases zero and
/// one. Both are therefore stale under SCCP preflight, even for the operator.
/// This check consumes no original and is confined to the isolated rehearsal.
pub(super) fn project(
    height: u64,
    raw: [&str; 4],
    due: &str,
    runtime_enactments: Option<&str>,
    revisions: [u64; 4],
) -> Checked<[String; 4]> {
    if !matches!(height, 22_429 | 22_436) {
        return Err(1150);
    }
    if due != EMPTY || runtime_enactments.is_some() {
        return Err(1151);
    }
    if revisions != [2; 4] {
        return Err(1152);
    }
    for (index, (store, pin)) in raw.into_iter().zip(PINS).enumerate() {
        if hex::encode(Sha256::digest(store.as_bytes())) != pin {
            return Err(1153 + index as u32);
        }
    }
    let [a, b, r, p] = raw;
    proposals(rows(p, 2)?)?;
    attempts(rows(a, 2)?)?;
    boards(rows(b, 2)?)?;
    credentials(rows(r, 10)?)?;
    Ok(std::array::from_fn(|_| EMPTY.to_owned()))
}
