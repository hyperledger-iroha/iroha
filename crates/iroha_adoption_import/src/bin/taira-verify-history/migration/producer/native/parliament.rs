//! One-time executable projection of two closed, predecessor-only ballots.
//!
//! The signed donor is the archive. Its raw records stay there with the
//! original proofs and receipts. Rehearsal cannot commission or ship this
//! projection. In particular it cannot turn the old purpose into a bootstrap
//! certificate, invoke an effect or create an executable retry.
//!
//! The old network is public. Any account that owns a contract or posts the
//! citizen's bond can add a proposal, any account can then open an attempt for
//! it, nobody can remove either, and the account that proposed the two
//! decisions can change its key. None of that may stop the cut. So a proposal
//! or an attempt that never took effect is named and left in the archive, with
//! its ballots and credentials. One that took effect is refused.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::{self, Write as _},
};

use super::{
    TAIRA_DISCRIMINANT,
    open_rows::Archived,
    reconstruct::archived::Old,
    triggers::{fields, member},
};
use iroha_adoption_import::decode_retired_literal;

use iroha_core::{
    governance::parliament_anonymous::{AnonymousExecutionOutcomeV1, AnonymousExecutionV1},
    state::GovernanceProposalStatus,
};
use iroha_data_model::{
    account::rekey::AccountRekeyTransitionProvenance,
    governance::{
        anonymous_ballot::{
            AnonymousGovernanceAttemptV1, ParliamentCredentialRecordV1,
            checked_anonymous_governance_attempt_id_v1,
        },
        types::{GovernanceAttemptStatusV1, GovernanceStageV1, ProposalContentId, ProposalKind},
    },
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

// First signed cut whose four stores were reviewed.
const EARLIEST: u64 = 22_429;

// SHA-256 over each complete stored JSON token, including every storage key,
// signature, board entry and assignment, with an empty undo image. The two
// original cuts use identical images. Never derive these pins from a proposed
// successor. The last one covers the two enacted proposals only, with the
// account that proposed them as it was then.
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
    /// The one attempt about this proposal. The old release opens a second one only after an
    /// attempt that was not enacted.
    attempt: &'static str,
    proposal: &'static str,
    credentials: &'static str,
}

const DECISIONS: [Decision; 2] = [
    Decision {
        start: 17_892,
        enacted: 18_071,
        content: "1aa11c0a5a55fb03845e3c64f5eae3f2cbc31ec85e7699d6afa03a60cc96e9d4",
        attempt: "e62b37a2ccf44cd549e1c1c39f736d76373a7adf357cc40cc1bda358ec9c7529",
        proposal: "592d3ae9f7a585d195ea81a3d4004542797b67b57e78adba3b3a56f91865ef96",
        credentials: "cbad2295c1688dcda978f31bad703ce4c8e4cdc76ac44387703a8cb510260245",
    },
    Decision {
        start: 21_448,
        enacted: 21_669,
        content: "c4401ae91c2204a87e1d72b4b129bff76c618b155833fb7751f8d4fdb65cb2ce",
        attempt: "aad024c8e4059c721cdda0ede5a34bef8e6b81f6074c3a14f73b95a8a810062e",
        proposal: "eafa2f1e2f5eeb28d3245cfa302cd7d06ba507c9537a0e83b724aed3eac3a4be",
        credentials: "4570b9f5a9005bd0cb9791cf326d4ddda660108ab5e075face8e2331bba26ec0",
    },
];

/// Every kind of proposal of the old release, by the name in its stored row.
///
/// Their handlers (`smartcontracts/isi/world.rs` 2845 to 3945 of the old release) each write one
/// row with the status "Proposed" and one event. None of them moves a balance, a bond or a lock:
/// the citizen's bond is a row of `citizens`, which is converted. The effect of a proposal comes
/// only with its enactment, and that changes the status.
const KINDS: [&str; 10] = [
    "DeployContract",
    "RuntimeUpgrade",
    "SccpRouteGovernance",
    "ValidationFeePolicy",
    "ValidationFeePayoutLifecycle",
    "MusubiRegistryGovernance",
    "SorafsProviderGovernance",
    "ContractLifecycleGovernance",
    "ContractEmergencyHold",
    "GlobalDataTriggerPermissionGovernance",
];

// Why a row stays in the archive only. Each text is fixed and holds nothing from the row.
const OPEN: &str = "an attempt in Parliament that had not ended: it ends with the cut";
const ENDED: &str = "an attempt in Parliament that ended without an effect";
const BALLOT: &str = "a ballot of an attempt in Parliament that never took effect";
const CREDENTIAL: &str = "a credential for an attempt in Parliament that never took effect";

/// Why the Parliament stores cannot be closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Refusal {
    pub(super) code: u32,
    /// The proposal, the attempt or the store that the code is about, in plain text.
    pub(super) about: Option<String>,
}

impl From<u32> for Refusal {
    fn from(code: u32) -> Self {
        Self { code, about: None }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.code)?;
        if let Some(about) = &self.about {
            write!(f, " {about}")?;
        }
        Ok(())
    }
}

/// Everything in the source State that decides about the four stores.
pub(super) struct Cut<'a> {
    pub(super) height: u64,
    /// The stores in the order of [`FIELDS`].
    pub(super) stores: [&'a str; 4],
    /// `parliament_anonymous_due`: the index of the attempts that have not ended.
    pub(super) due: &'a str,
    /// `parliament_anonymous_runtime_enactments`, a store that this release does not write.
    pub(super) runtime_enactments: Option<&'a str>,
    /// `parliament_attempts`: the attempts of the ordinary Parliament.
    pub(super) ordinary_attempts: &'a str,
    /// `account_rekey_records`: the former IDs of every account with an alias.
    pub(super) histories: &'a str,
    /// The heads of the bridge route and of its light client, before and after the last block.
    pub(super) revisions: [u64; 4],
}

/// The closed Parliament stores.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Closed {
    /// The four stores of the new State, all empty.
    pub(super) stores: [String; 4],
    /// `governance_proposals` with the two enacted decisions only, for the ordinary check of
    /// their owner. A dropped proposal may name an account that nobody registered.
    pub(super) known: String,
    /// The IDs of the proposals that stay in the archive only, sorted. They have a list of their
    /// own: [`archived`] has the rows of the three other stores.
    pub(super) archived: Vec<String>,
}

fn sha(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// A stored key of 32 bytes in the spelling of the old release's own messages.
fn id(key: &str) -> Option<String> {
    let id = <[u8; 32]>::decode_json_key(key).ok()?;
    (hex::encode_upper(id) == key).then(|| hex::encode(id))
}

/// A store with the rows of the two decisions apart from all others.
#[derive(Debug, PartialEq, Eq)]
struct Divided<'a> {
    /// The rows of the decisions as one store, in their order and without an undo image.
    known: String,
    /// The current text of every other row, by its stored key.
    further: BTreeMap<String, &'a str>,
}

/// Divide a store. `known` says of a key and a row whether it belongs to a decision.
///
/// No other row goes on, so its undo row does not count: the archive holds both. An undo row of
/// a decision must equal the current row. The old release writes such a row for each proposal
/// when any account changes its key: it opens every row to look for that account
/// (`replace_account_id_in_governance`). The row then says that block A changed nothing. Every
/// other undo row is a change in A, and one more old block removes it from the State.
fn divide<'a>(
    store: &str,
    raw: &'a str,
    known: impl Fn(&str, &str) -> Checked<bool>,
) -> Result<Divided<'a>, Refusal> {
    let root = fields(raw, 0..raw.len())?;
    let (undo, now) = (member(&root, "revert")?, member(&root, "blocks")?);
    if root.len() != 2 {
        return Err(1163.into());
    }
    let mut further = BTreeMap::new();
    let mut decided = BTreeMap::new();
    for (key, span) in fields(raw, now)? {
        let row = &raw[span];
        if known(&key, row)? {
            decided.insert(key, row);
        } else {
            further.insert(key, row);
        }
    }
    for (key, span) in fields(raw, undo)? {
        if further.contains_key(&key) {
            continue;
        }
        let prior = fields(raw, span).unwrap_or_default();
        let same = prior.len() == 1
            && prior
                .get("value")
                .zip(decided.get(&key))
                .is_some_and(|(prior, row)| raw[prior.clone()] == **row);
        if !same {
            let row = key.to_ascii_lowercase();
            return Err(Refusal {
                code: 1185,
                about: Some(format!("undo_row_of={store} row={}", row.escape_debug())),
            });
        }
    }
    let mut text = String::from(r#"{"revert":{},"blocks":{"#);
    for (index, (key, row)) in decided.iter().enumerate() {
        let comma = if index > 0 { "," } else { "" };
        let key = json::to_json(key).map_err(|_| 1163u32)?;
        write!(text, "{comma}{key}:{row}").map_err(|_| 1163u32)?;
    }
    text.push_str("}}");
    Ok(Divided {
        known: text,
        further,
    })
}

/// The first proposal with an attempt beyond the two known ones, for the message only.
fn opened(raw: &str) -> Option<String> {
    let table: Value = json::from_str(raw).ok()?;
    let rows = table.as_object()?.get("blocks")?.as_object()?;
    rows.values().find_map(|row| {
        let attempt = row.as_object()?.get("attempt")?.as_object()?;
        let content = attempt.get("proposal_content_id")?.as_str()?;
        let named = content.len() == 64 && content.bytes().all(|b| b.is_ascii_hexdigit());
        (named && DECISIONS.iter().all(|d| d.content != content))
            .then(|| format!("proposal={content}"))
    })
}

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

/// The former IDs of the account `active`, by the ID history of the State.
///
/// The history belongs to an alias. For each former ID it says whether the account changed its
/// key or the alias went to another account. Only the key changes after the last such handover
/// belong to `active`. An account without an alias has no history, so nothing proves its former
/// ID.
fn predecessors(histories: &str, active: &str) -> Checked<BTreeSet<String>> {
    let table: Value = json::from_str(histories).map_err(|_| 1187u32)?;
    let records = get(&table, "blocks")?.as_object().ok_or(1187u32)?;
    let mut found = BTreeSet::new();
    for record in records.values() {
        if get(record, "active_account_id")?.as_str() != Some(active) {
            continue;
        }
        let former: Vec<String> = typed(get(record, "previous_account_ids")?)?;
        let how: Vec<AccountRekeyTransitionProvenance> =
            typed(get(record, "transition_provenance")?)?;
        if former.len() != how.len() {
            return Err(1187);
        }
        let proven = how
            .iter()
            .rev()
            .take_while(|how| **how == AccountRekeyTransitionProvenance::AccountIdRekey)
            .count();
        found.extend(former.into_iter().rev().take(proven));
    }
    Ok(found)
}

/// The two enacted decisions as one store, exactly as they are now.
///
/// They must be the reviewed bytes, whose digest is `pin`. Only the account that proposed them may
/// have another ID, and only if the ID history proves that it is the same account.
fn decided(raw: &str, histories: &str, pin: &str) -> Checked<String> {
    let root = fields(raw, 0..raw.len())?;
    let table = fields(raw, member(&root, "blocks")?)?;
    let row = |d: &Decision| {
        let span = member(&table, &d.content.to_ascii_uppercase()).map_err(|_| 1156u32)?;
        fields(raw, span)
    };
    let (first, second) = (row(&DECISIONS[0])?, row(&DECISIONS[1])?);
    let now: String = json::from_str(&raw[member(&first, "proposer")?]).map_err(|_| 1156u32)?;
    // The order of the record and of the stored keys, so that the digest covers every byte.
    let store = |proposer: &str| -> Checked<String> {
        let proposer = json::to_json(proposer).map_err(|_| 1156u32)?;
        let mut out = String::from(r#"{"revert":{},"blocks":{"#);
        for (index, (d, row)) in DECISIONS.iter().zip([&first, &second]).enumerate() {
            if row.len() != 4 {
                return Err(1156);
            }
            if index > 0 {
                out.push(',');
            }
            write!(
                out,
                r#""{}":{{"proposer":{proposer},"kind":{},"created_height":{},"status":{}}}"#,
                d.content.to_ascii_uppercase(),
                &raw[member(row, "kind")?],
                &raw[member(row, "created_height")?],
                &raw[member(row, "status")?],
            )
            .map_err(|_| 1156u32)?;
        }
        out.push_str("}}");
        Ok(out)
    };
    let current = store(&now)?;
    if raw[member(&first, "proposer")?] != raw[member(&second, "proposer")?] {
        return Err(1156);
    }
    if sha(&current) == pin {
        return Ok(current);
    }
    for former in predecessors(histories, &now)? {
        if sha(&store(&former)?) == pin {
            return Ok(current);
        }
    }
    Err(1156)
}

/// One row that stays in the archive only.
fn left(table: &'static str, key: String, row: &str, why: &'static str) -> Archived {
    Archived {
        table,
        key,
        // No attempt, ballot or credential names an account that made it.
        owner: String::new(),
        why,
        signed: false,
        undo: false,
        sha256: Archived::digest(row),
        kept: false,
        detail: String::new(),
    }
}

/// Read one further proposal completely, and require that it never took effect.
///
/// Its payload is not decoded, because a payload can name accounts in the old form, and nothing
/// of the row enters the new State. The result is its ID.
fn unused(key: &str, raw: &str, height: u64) -> Result<String, Refusal> {
    let id = id(key).ok_or(1183u32)?;
    let refuse = |code| Refusal {
        code,
        about: Some(format!("proposal={id}")),
    };
    let read = || -> Checked<GovernanceProposalStatus> {
        let row = fields(raw, 0..raw.len())?;
        let kind = fields(raw, member(&row, "kind")?)?;
        member(&kind, "payload")?;
        let text = |name: &str, from: &BTreeMap<_, _>| -> Checked<String> {
            json::from_str(&raw[member(from, name)?]).map_err(|_| 1183)
        };
        let created: u64 =
            json::from_str(&raw[member(&row, "created_height")?]).map_err(|_| 1183u32)?;
        let proposer = text("proposer", &row)?;
        decode_retired_literal(&proposer, TAIRA_DISCRIMINANT).map_err(|_| 1183u32)?;
        if row.len() != 4
            || kind.len() != 2
            || !KINDS.contains(&text("kind", &kind)?.as_str())
            || !(1..=height).contains(&created)
        {
            return Err(1183);
        }
        json::from_str(&raw[member(&row, "status")?]).map_err(|_| 1183)
    };
    match read().map_err(|_| refuse(1183))? {
        GovernanceProposalStatus::Enacted => Err(refuse(1184)),
        _ => Ok(id),
    }
}

/// Split `governance_proposals` into the two enacted decisions, as one store, and the IDs of all
/// further proposals.
fn split(
    raw: &str,
    histories: &str,
    height: u64,
    pin: &str,
) -> Result<(String, Vec<String>), Refusal> {
    let Divided { known, further } = divide(FIELDS[3], raw, |key, _| {
        Ok(DECISIONS
            .iter()
            .any(|d| d.content.to_ascii_uppercase() == key))
    })?;
    let known = decided(&known, histories, pin)?;
    proposals(rows(&known, 2)?)?;
    let further = further
        .into_iter()
        .map(|(key, row)| unused(&key, row, height))
        .collect::<Result<_, _>>()?;
    Ok((known, further))
}

/// The text at the end of a path of members.
fn at<'a>(raw: &'a str, path: &[&str]) -> Checked<&'a str> {
    let mut span = 0..raw.len();
    for name in path {
        span = member(&fields(raw, span)?, name)?;
    }
    Ok(&raw[span])
}

fn text_at(raw: &str, path: &[&str]) -> Checked<String> {
    json::from_str(at(raw, path)?).map_err(|_| 1186)
}

fn decides(attempt: &str) -> bool {
    DECISIONS.iter().any(|d| d.attempt == attempt)
}

/// An attempt beyond the two known ones.
struct Attempt {
    proposal: String,
    /// Whether the index must name it. `None` allows both: an approval by a Parliament that
    /// binds nobody ends the attempt at once, and every other approval has an effect to come.
    due: Option<bool>,
    /// The seats that somebody took. A credential is stored under the ID of its seat.
    seats: BTreeSet<String>,
}

/// Read one further attempt, and require that it never took effect.
///
/// An approved attempt whose effect was still due has the status "Certified". Only the enactment
/// changes the bridge, and it writes the status "Enacted" together with the effect
/// (`governance/parliament_anonymous/enactment.rs` of the old release).
fn unfinished(key: &str, raw: &str) -> Result<Attempt, Refusal> {
    let refuse = |code| Refusal {
        code,
        about: Some(format!("attempt={}", key.escape_debug())),
    };
    let read = || -> Checked<Attempt> {
        let proposal = text_at(raw, &["attempt", "proposal_content_id"])?;
        let hex = proposal.len() == 64 && proposal.bytes().all(|b| b.is_ascii_hexdigit());
        if text_at(raw, &["attempt", "id"])? != key
            || !hex
            || DECISIONS.iter().any(|d| d.content == proposal)
        {
            return Err(1186);
        }
        let status = text_at(raw, &["attempt", "status", "status"])?;
        let outcome = match at(raw, &["execution"])? {
            "null" => None,
            _ => Some(text_at(raw, &["execution", "outcome", "outcome"])?),
        };
        let due = match (status.as_str(), outcome.as_deref()) {
            ("Enacted", _) | (_, Some("Enacted")) => return Err(1188),
            ("Active", None) => Some(true),
            ("Certified", None) => None,
            ("Rejected", None)
            | ("Superseded", Some("Superseded"))
            | ("ExecutionFailed", Some("ExecutionFailed")) => Some(false),
            _ => return Err(1186),
        };
        let generations: Value = json::from_str(at(raw, &["generations"])?).map_err(|_| 1186u32)?;
        let list = |value: &Value| value.as_array().cloned().ok_or(1186u32);
        let mut seats = BTreeSet::new();
        for generation in list(&generations)? {
            for election in list(get(&generation, "elections")?)? {
                for seat in list(get(&election, "accepted")?)? {
                    seats.insert(seat.as_str().ok_or(1186u32)?.to_owned());
                }
            }
        }
        Ok(Attempt {
            proposal,
            due,
            seats,
        })
    };
    read().map_err(|code| refuse(if code == 1188 { code } else { 1186 }))
}

/// Split the three stores of the anonymous Parliament into the rows of the two decisions, as
/// stores, and the rows of all further attempts.
///
/// `due` is an index that the old release derives from the attempts and their ballots. It says
/// nothing that the attempts do not say, so its rows are checked but not listed.
fn beyond(stores: [&str; 3], due: &str) -> Result<([String; 3], Vec<Archived>), Refusal> {
    let [attempts, ballots, credentials] = stores;
    let index = |image: &str| {
        let root = fields(due, 0..due.len())?;
        fields(due, member(&root, image)?)
    };
    let (now, undo) = index("blocks")
        .and_then(|now| Ok((now, index("revert")?)))
        .map_err(|_| 1151u32)?;

    let mut archived = Vec::new();
    let mut seats = BTreeSet::new();
    let attempts = divide(FIELDS[0], attempts, |key, _| Ok(decides(key)))?;
    // Nothing else is in the index: no decision, and no attempt that is not there.
    let mut wrong = now
        .keys()
        .chain(undo.keys())
        .find(|key| !attempts.further.contains_key(*key));
    for (key, row) in &attempts.further {
        let found = unfinished(key, row)?;
        let open = now.contains_key(key);
        if found.due.is_some_and(|due| due != open) {
            wrong = wrong.or(Some(key));
        }
        seats.extend(found.seats);
        archived.push(Archived {
            detail: format!("proposal={}", found.proposal),
            ..left(FIELDS[0], key.clone(), row, if open { OPEN } else { ENDED })
        });
    }
    if let Some(key) = wrong {
        return Err(Refusal {
            code: 1151,
            about: Some(format!("attempt={}", key.escape_debug())),
        });
    }

    const ATTEMPT: [&str; 3] = ["context", "body_context", "governance_attempt_id"];
    let ballots = divide(FIELDS[1], ballots, |_, row| {
        text_at(row, &ATTEMPT).map(|attempt| decides(&attempt))
    })?;
    for (key, row) in &ballots.further {
        if !attempts.further.contains_key(&text_at(row, &ATTEMPT)?) {
            return Err(Refusal {
                code: 1186,
                about: Some(format!("ballot={}", key.escape_debug())),
            });
        }
        archived.push(left(FIELDS[1], key.clone(), row, BALLOT));
    }
    // A credential names no attempt. One that no further attempt explains must belong to a
    // decision, and the digest of those refuses every other one.
    let credentials = divide(FIELDS[2], credentials, |key, _| Ok(!seats.contains(key)))?;
    for (key, row) in &credentials.further {
        archived.push(left(FIELDS[2], key.clone(), row, CREDENTIAL));
    }
    Ok(([attempts.known, ballots.known, credentials.known], archived))
}

/// Require that the rows of the two decisions in one of the first three stores are the reviewed
/// ones.
fn reviewed(index: usize, known: &str) -> Checked<()> {
    if sha(known) == PINS[index] {
        Ok(())
    } else {
        Err(1153 + index as u32)
    }
}

/// Check the Parliament stores of a signed cut and close them.
///
/// Four rules decide:
///
/// 1. The two enacted decisions are there and are the reviewed ones ([`PINS`]). Only the account
///    that proposed them may have another ID, if the ID history proves it.
/// 2. Nothing else ever took effect: no runtime enactment, no further proposal or attempt with
///    the status "Enacted". The revisions of TON testnet's route and light client are exactly
///    two both before and after the donor block. The two proposals carry bases zero and one. Both
///    are therefore stale under SCCP preflight, even for the operator.
/// 3. Every further proposal and every further attempt, with its ballots and its credentials,
///    stays in the archive, whether it has ended or not, and each one is named. It
///    never took effect and holds no money: the citizen's bond is a row of `citizens`, and no
///    step of an attempt moves a balance.
/// 4. An undo row of a decision that equals the current row is no change.
///
/// The height only excludes sources from before these stores were closed. This check consumes no
/// original and is confined to the isolated rehearsal.
///
/// # Errors
///
/// 1150: a cut before the reviewed stores. 1151: an index that does not agree with the attempts,
/// or a runtime enactment. 1152: another revision. 1153 and 1156: a decision that is not the
/// reviewed one. 1154 and 1155: a ballot or a credential that belongs to no attempt. 1182: an
/// ordinary attempt. Only a manager of the Parliament could open one. 1183: a proposal in another
/// form. 1184: a further proposal that took effect. 1185: a change of a decision in the last
/// block. 1186: an attempt or a ballot in another form. 1187: an ID history in another form.
/// 1188: a further attempt that took effect.
pub(super) fn close(cut: &Cut<'_>) -> Result<Closed, Refusal> {
    let [attempts_now, ballots_now, credentials_now, proposals_now] = cut.stores;
    if cut.height < EARLIEST {
        return Err(1150.into());
    }
    if cut.runtime_enactments.is_some() {
        return Err(1151.into());
    }
    if cut.revisions != [2; 4] {
        return Err(1152.into());
    }
    if cut.ordinary_attempts != EMPTY {
        return Err(Refusal {
            code: 1182,
            about: opened(cut.ordinary_attempts),
        });
    }
    let (known, _) = beyond([attempts_now, ballots_now, credentials_now], cut.due)?;
    for (index, store) in known.iter().enumerate() {
        reviewed(index, store)?;
    }
    let [known_attempts, known_ballots, known_credentials] = &known;
    attempts(rows(known_attempts, 2)?)?;
    boards(rows(known_ballots, 2)?)?;
    credentials(rows(known_credentials, 10)?)?;
    let (known, archived) = split(proposals_now, cut.histories, cut.height, PINS[3])?;
    Ok(Closed {
        stores: std::array::from_fn(|_| EMPTY.to_owned()),
        known,
        archived,
    })
}

/// The rows of Parliament for the collection of all rows that stay in the archive: attempts,
/// ballots and credentials. A proposal is named in [`Closed::archived`].
///
/// This does not ask whether the rows of the two decisions are the reviewed ones. [`close`] does,
/// in the same conversion, and it finds the further rows with the same function.
///
/// # Errors
///
/// 1105: a store is not there. 1151, 1185, 1186 and 1188 as in [`close`].
pub(super) fn archived(old: &Old<'_>) -> Result<Vec<Archived>, Vec<String>> {
    let table = |name: &str| {
        let text = old.world.get(name).ok_or(1105u32)?;
        Ok::<&str, Refusal>(text)
    };
    let read = || {
        let [attempts, ballots, credentials, _] = FIELDS;
        let stores = [table(attempts)?, table(ballots)?, table(credentials)?];
        beyond(stores, table("parliament_anonymous_due")?)
    };
    let (_, rows) = read().map_err(|refusal: Refusal| vec![refusal.to_string()])?;
    Ok(rows)
}
