//! Offline custody of the signed pre-commitment multisig occurrences.
//!
//! The rule accepts any number of closed proposals. Each one must prove its own identity,
//! instructions and terminal record, and one that ran also its approval outcome. The time of
//! the record must fit its status. By the decision of the owner of 25 December 2026 this
//! includes a proposal that expired (question 22), one whose account changed its signers or its
//! quorum later or was recovered (question 23), and one that was canceled without an approved
//! proposal (question 28).
//! An open proposal ends with the cut, whatever its deadline ([`ended`], working choice under
//! owner question 18). Its account must be registered. Everything else refuses the cut by name.
//! Every accepted proposal is reserved under its old and its new name, and nothing else of it is
//! carried over: no approval from before the cut counts for anything after it. The validators
//! sign the count and the digest of these reservations, and an independent verifier derives them
//! again. [`archived`] names each proposal that ends with the cut.
//!
//! The rows come from the authenticated State, never from any replacement controller
//! or an index supplied with the candidate. No old vote is valid over a new identifier.
//! The archive is only an in-memory counterpart of the retained signed donor.
//! This module never provides a transaction, terminal effect or checkpoint.
use super::{
    TAIRA_DISCRIMINANT,
    open_rows::Archived,
    reconstruct::archived::Old,
    triggers::{fields as members, member},
};
use iroha_adoption_import::{predecessor::predecessor_id_bytes, retired_literal};
use iroha_core::smartcontracts::isi::multisig::{
    TairaReservationCommitment, measure_taira_reservations, taira_reservation_rows,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId, account::AccountController, sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use iroha_model_base::state_path::StatePath;
use norito::core::WireLayout;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

#[path = "multisig_archive/refusal.rs"]
mod refusal;
use refusal::{Open, Refusal};

type Rows = BTreeMap<StatePath, Vec<u8>>;
type Checked<T> = Result<T, u32>;

// The complete set of old stores, in byte order. Another store refuses the cut.
const GROUPS: [&str; 6] = [
    "account",
    "approval-outcome",
    "proposal",
    "proposal-terminal",
    "proposal-terminal-execution",
    "signatory",
];
const DOMAIN: &[u8] = b"iroha:taira:historical-multisig:v1\0";
// First signed donor of the reviewed captures, and its block time.
const EARLIEST: u64 = 22_436;
const DONOR_TIME: u64 = 1_797_808_764_231;

/// Refuse a source from before the reviewed captures.
///
/// This does not accept a cut by its height. [`reservations`] checks every proposal of the
/// source by itself, and [`super::multisig_registry`] every registered account.
fn verify_cut(height: u64, time: u64, snapshot: [u8; 32]) -> Checked<()> {
    if height < EARLIEST || time < DONOR_TIME || snapshot == [0; 32] {
        return Err(1290);
    }
    Ok(())
}

pub(super) fn reserved(path: &StatePath) -> bool {
    let key = path.as_ref();
    key == "multisig" || key.starts_with("multisig/")
}

fn group(path: &StatePath) -> Checked<&str> {
    let key = path.as_ref();
    let (name, suffix) = key
        .strip_prefix("multisig/")
        .and_then(|s| s.split_once('/'))
        .ok_or(1291u32)?;
    // Keys in the independent codec output are unescaped ASCII paths.
    if suffix.is_empty()
        || !GROUPS.contains(&name)
        || !key
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
    {
        return Err(1291);
    }
    Ok(name)
}

// Independent format: SHA-256 of compact, key-sorted [path, lowerhex]
// pairs. Stream the framing, with no application-defined output names.
fn measure<'a>(
    rows: impl Iterator<Item = (&'a StatePath, &'a Vec<u8>)>,
) -> Checked<(u32, [u8; 32])> {
    let mut h = Sha256::new();
    h.update(b"[");
    let mut n = 0u32;
    for (path, value) in rows {
        group(path)?;
        // No upper limit: an old transaction could hold 16 MB, and a proposal keeps its
        // instructions for ever. `asset_state` limits the whole table.
        if value.is_empty() {
            return Err(1292);
        }
        if n > 0 {
            h.update(b",");
        }
        n = n.checked_add(1).ok_or(1292u32)?;
        h.update(b"[\"");
        h.update(path.as_ref().as_bytes());
        h.update(b"\",\"");
        h.update(hex::encode(value).as_bytes());
        h.update(b"\"]");
    }
    h.update(b"]");
    Ok((n, h.finalize().into()))
}

// The digest of all original rows for the report: for each store its name, its count and the
// digest of its rows. The counts come from the rows.
fn commitment(rows: &Rows) -> Checked<[u8; 32]> {
    for key in rows.keys() {
        group(key)?;
    }
    let mut result = Sha256::new();
    result.update(DOMAIN);
    for name in GROUPS {
        let (n, hash) = measure(rows.iter().filter(|(path, _)| group(path) == Ok(name)))?;
        result.update(name.as_bytes());
        result.update([0]);
        result.update(n.to_be_bytes());
        result.update(hash);
    }
    Ok(result.finalize().into())
}

// The registry changes the concrete account bytes and thus the proposal ID
// even for a repeated nonce. Reserve both spellings in the projected state.
// Never construct a native pending or terminal state from a past approval.
type Reservations = BTreeMap<Hash, (Hash, Hash)>;
const RESERVATION_DOMAIN: &[u8] = b"iroha:taira:multisig-reservations:v1\0";

// The independent replay decoded all historical instructions under their
// original schemas. Here only inspect the field boundaries of those exact
// frames. Do not decode or execute old instructions with the new executor.
#[derive(norito::Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigProposalState")]
struct Pending;
#[derive(norito::Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigProposalTerminalState")]
struct Terminal;
#[derive(norito::Encode, norito::NoritoSchema)]
#[norito_schema(
    name = "iroha_executor_data_model::isi::multisig::MultisigProposalTerminalExecutionStateV1"
)]
struct Execution;
#[derive(norito::Encode, norito::NoritoSchema)]
#[norito_schema(name = "iroha_executor_data_model::isi::multisig::MultisigApprovalOutcomeV1")]
struct Outcome;

fn frame<T: norito::NoritoSerialize>(raw: &[u8]) -> Checked<&[u8]> {
    norito::canonical_frame_payload::<T>(raw, WireLayout::Compact.code()).map_err(|_| 1298)
}

// The first part of a record, which stands after its own length, and the rest.
fn part(raw: &[u8]) -> Checked<(&[u8], &[u8])> {
    let (len, skip) = norito::core::read_len_from_slice_with_flags(raw, WireLayout::Compact.code())
        .map_err(|_| 1298u32)?;
    raw.get(skip..)
        .and_then(|rest| rest.split_at_checked(len))
        .ok_or(1298)
}

fn fields<const N: usize>(mut raw: &[u8]) -> Checked<[&[u8]; N]> {
    let mut fields = [&[][..]; N];
    for field in &mut fields {
        (*field, raw) = part(raw)?;
    }
    if !raw.is_empty() {
        return Err(1298);
    }
    Ok(fields)
}

fn exact<T: norito::codec::Decode>(raw: &[u8]) -> Checked<T> {
    let result = norito::codec::decode_adaptive::<T>(raw).map_err(|_| 1298u32)?;
    norito::codec::verify_exact_payload(&result, raw).map_err(|_| 1298u32)?;
    Ok(result)
}

// Mirror MultisigProposalId::derive. The historical owner is the original
// controller. The proposed native owner is the same controller's commitment.
#[derive(norito::Encode, norito::Decode, Clone, Copy)]
struct Nonce([u8; 32]);

#[derive(norito::Encode)]
struct Occurrence<T> {
    domain: String,
    network_id: NetworkId,
    account: T,
    nonce: Nonce,
}

fn occurrence<T: norito::codec::Encode>(
    network_id: NetworkId,
    account: T,
    nonce: Nonce,
) -> Checked<Hash> {
    if network_id.as_bytes() != &TAIRA_NETWORK_ID_V1 || nonce.0 == [0; 32] {
        return Err(1299);
    }
    HashOf::try_new(&Occurrence {
        domain: "iroha.multisig.proposal-occurrence.v1".into(),
        network_id,
        account,
        nonce,
    })
    .map(Hash::from)
    .map_err(|_| 1299)
}

fn lookup<'a>(rows: &'a Rows, key: &str) -> Result<&'a [u8], Refusal> {
    let path = key.parse::<StatePath>().map_err(|_| 1300u32)?;
    rows.get(&path)
        .map(Vec::as_slice)
        .ok_or_else(|| Refusal::missing(key))
}

fn reserve(
    slots: &mut Reservations,
    original: Hash,
    mapped: Hash,
    instructions: Hash,
) -> Checked<()> {
    if original == mapped
        || slots.contains_key(&original)
        || slots.contains_key(&mapped)
        || slots
            .values()
            .any(|(seen, _)| *seen == mapped || *seen == original)
    {
        return Err(1301);
    }
    slots.insert(original, (mapped, instructions));
    Ok(())
}

#[derive(Default)]
struct History {
    // The transaction and the proposal of each execution. One transaction can run several.
    executed: BTreeSet<(Hash, Hash)>,
    // Terminal and outcome rows that an execution record has already explained.
    explained: BTreeSet<StatePath>,
}

struct Original<'a> {
    network: &'a [u8],
    owner: &'a [u8],
    nonce: &'a [u8],
    id: &'a [u8],
    hash: &'a [u8],
    body: &'a [u8],
}

// The identity that the owner and the nonce prove. The account is its old fingerprint, and
// `native` is the fingerprint of its ID on this line.
struct Proven {
    account: Hash,
    native: Hash,
    original: Hash,
    mapped: Hash,
    instructions: Hash,
}

impl History {
    fn execution<'a>(
        &mut self,
        rows: &Rows,
        path: &StatePath,
        raw: &'a [u8],
    ) -> Result<Original<'a>, Refusal> {
        let [terminal, entry_owner, height, receipt] = fields(frame::<Execution>(raw)?)?;
        let [owner, id, hash, value, status, closed] = fields(terminal)?;
        let [network, nonce, inner, _, body, _, expires, _] = fields(value)?;
        if inner != id || owner != entry_owner {
            return Err(1302u32.into());
        }
        let fingerprint = Hash::new(owner);
        let [proposal] = fields(id)?;
        let proposal = exact::<Hash>(proposal)?;
        let entry = exact::<Hash>(receipt)?;
        let key = format!("{entry}/{fingerprint}/{proposal}");
        let state = format!("multisig/proposal-terminal/{fingerprint}/{proposal}");
        if path.as_ref() != format!("multisig/proposal-terminal-execution/{key}")
            || frame::<Terminal>(lookup(rows, &state)?)? != terminal
        {
            return Err(1303u32.into());
        }
        self.explained.insert(state.parse().map_err(|_| 1303u32)?);
        let _: u64 = exact(height)?;
        let status = exact::<u32>(status)?;
        match status {
            // Finalized. The approval that ran the proposal left its outcome.
            0 => {
                let effect = format!("multisig/approval-outcome/{key}");
                let result = frame::<Outcome>(lookup(rows, &effect)?)?;
                let expected = [owner, owner, id, hash, &[0; 4], height, receipt];
                if fields::<7>(result)? != expected || !self.executed.insert((entry, proposal)) {
                    return Err(1304u32.into());
                }
                self.explained.insert(effect.parse().map_err(|_| 1304u32)?);
            }
            // Canceled or expired: it did not run. Decisions of the owner, 25 December 2026:
            // a cancellation needs no approved proposal in the same transaction (question 28),
            // and a proposal that was closed after its deadline is carried over (question 22).
            1 | 2 => {}
            status => return Err(Refusal::unknown_status(proposal, status)),
        }
        // The old release writes "expired" only from the deadline on, and the two others only
        // before it. `closed` is the time of the block that closed the proposal. The deadline is
        // the time of the block that proposed it plus the time limit.
        let (closed, expires) = (exact::<u64>(closed)?, exact::<u64>(expires)?);
        if (status == 2) != (closed >= expires) {
            return Err(Refusal::untimely(proposal, status, closed, expires));
        }
        Ok(Original {
            network,
            owner,
            nonce,
            id,
            hash,
            body,
        })
    }

    // Every terminal record and every approval outcome belongs to a proven proposal. These are
    // the terminal records and the outcomes that do not.
    fn unexplained<'a>(
        &self,
        rows: &'a Rows,
        proven: &BTreeMap<Hash, Proven>,
    ) -> Result<[Vec<&'a StatePath>; 2], Refusal> {
        let [mut closed, mut outcomes] = [Vec::new(), Vec::new()];
        for (path, raw) in rows {
            if self.explained.contains(path) {
                continue;
            }
            match group(path)? {
                "proposal-terminal" => closed.push(path),
                "approval-outcome" => {
                    if !unfinished(path, raw, proven).map_err(|refusal| refusal.at(path))? {
                        outcomes.push(path);
                    }
                }
                _ => {}
            }
        }
        Ok([closed, outcomes])
    }
}

// An approval that did not reach the quorum also leaves an outcome. It must name a proposal of
// this State. The outcome of an execution was compared with its terminal record instead.
fn unfinished(
    path: &StatePath,
    raw: &[u8],
    proven: &BTreeMap<Hash, Proven>,
) -> Result<bool, Refusal> {
    let [entry_owner, owner, id, hash, status, _, receipt] = fields(frame::<Outcome>(raw)?)?;
    let [proposal] = fields(id)?;
    let proposal = exact::<Hash>(proposal)?;
    let status = exact::<u32>(status)?;
    if status > 1 {
        return Err(Refusal::unknown_status(proposal, status));
    }
    let entry = exact::<Hash>(receipt)?;
    let account = Hash::new(owner);
    let instructions = exact::<Hash>(hash)?;
    Ok(status == 1
        && entry_owner == owner
        && path.as_ref() == format!("multisig/approval-outcome/{entry}/{account}/{proposal}")
        && proven
            .get(&proposal)
            .is_some_and(|p| p.account == account && p.instructions == instructions))
}

// Rebuild both names of a proposal from its owner and nonce, and the hash of its instructions.
// The owner in the record is the controller itself, so the names need no registered account.
fn prove(p: &Original<'_>) -> Checked<Proven> {
    let controller = exact::<AccountController>(p.owner)?;
    let projected = controller.account_id().map_err(|_| 1305u32)?;
    let native = HashOf::try_new(&projected).map_err(|_| 1305u32)?;
    let account = Hash::new(p.owner);
    let network = exact::<NetworkId>(p.network)?;
    let nonce = exact::<Nonce>(p.nonce)?;
    let original = occurrence(network, controller, nonce)?;
    let mapped = occurrence(network, projected, nonce)?;
    let instructions = Hash::new(p.body);
    let [outer] = fields(p.id)?;
    if exact::<Hash>(outer)? != original || exact::<Hash>(p.hash)? != instructions {
        return Err(1305);
    }
    Ok(Proven {
        account,
        native: Hash::from(native),
        original,
        mapped,
        instructions,
    })
}

// Whether the account of a proposal is registered in the old rows and in the converted ones.
// `registry` is absent when the registry could not be converted.
fn registered(p: &Proven, rows: &Rows, registry: Option<&Rows>) -> bool {
    let holds =
        |rows: &Rows, account: Hash| lookup(rows, &format!("multisig/account/{account}")).is_ok();
    holds(rows, p.account) && registry.is_none_or(|registry| holds(registry, p.native))
}

/// A proposal that nobody closed before the cut.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Ended {
    path: StatePath,
    /// The old address of the multisig account.
    account: String,
    /// The deadline in milliseconds. It decides nothing.
    expires: u64,
    /// How many accounts approved it.
    approvals: usize,
}

// The number of accounts that approved an open proposal: a count in eight bytes, then each old
// account after its own length.
fn approvals(raw: &[u8]) -> Checked<usize> {
    let (count, mut rest) = raw.split_first_chunk::<8>().ok_or(1298u32)?;
    let mut voters = BTreeSet::new();
    while !rest.is_empty() {
        let (voter, next) = part(rest)?;
        if !voters.insert(voter) {
            return Err(1298);
        }
        rest = next;
    }
    if voters.len() as u64 != u64::from_le_bytes(*count) {
        return Err(1298);
    }
    Ok(voters.len())
}

/// Say what happens to an open proposal: it ends with the cut, whatever its deadline.
///
/// WORKING CHOICE, owner question 18. Every signer of any multisig account can open a proposal
/// with a deadline as far away as the account allows, so a refusal here would give one ordinary
/// account the power to stop the cut. The members propose it again on the new line. This is the
/// only place that decides this. A no of the owner brings a refusal back here, for a deadline that
/// is not before the time of block A.
///
/// The old network ran a proposal only when its approvals reached the quorum in one of its own
/// blocks. After the cut its record is gone and both of its names are reserved, so no approval
/// can find it, neither an old one nor a new one.
fn ended(path: &StatePath, owner: &[u8], expires: u64, voters: &[u8]) -> Checked<Ended> {
    let account = predecessor_id_bytes(&exact::<AccountController>(owner)?).map_err(|_| 1305u32)?;
    Ok(Ended {
        path: path.clone(),
        account: retired_literal(&account, TAIRA_DISCRIMINANT).map_err(|_| 1305u32)?,
        expires,
        approvals: approvals(voters)?,
    })
}

// Derive the reservations from the source rows alone, and name the proposals that end with the
// cut. The deadline of a proposal changes no reservation.
//
// Decision of the owner, 25 December 2026, question 23: a closed proposal is carried over
// although its account is not registered any more. A change of the signers or of the quorum and
// an account recovery remove the registration. Each of them first closes the open proposals,
// so an open proposal still needs its account.
//
// A damaged row stops the search. The reasons in sound rows are collected, and those that no
// later block cures come first.
fn reservations(
    rows: &Rows,
    registry: Option<&Rows>,
) -> Result<(Reservations, Vec<Ended>), Refusal> {
    let mut slots = Reservations::new();
    let mut history = History::default();
    let mut proven = BTreeMap::new();
    let mut unregistered = Vec::new();
    let mut open = Vec::new();
    for (path, raw) in rows {
        let kind = group(path)?;
        let mut check = || -> Result<(), Refusal> {
            let (p, end) = match kind {
                "proposal" => {
                    let [network, owner, nonce, id, hash, _, body, _, expires, voters] =
                        fields(frame::<Pending>(raw)?)?;
                    let pending = Original {
                        network,
                        owner,
                        nonce,
                        id,
                        hash,
                        body,
                    };
                    let end = ended(path, owner, exact::<u64>(expires)?, voters)?;
                    (pending, Some(end))
                }
                "proposal-terminal-execution" => (history.execution(rows, path, raw)?, None),
                _ => return Ok(()),
            };
            let p = prove(&p)?;
            if let Some(end) = end {
                if path.as_ref() != format!("multisig/proposal/{}/{}", p.account, p.original) {
                    return Err(1305u32.into());
                }
                if !registered(&p, rows, registry) {
                    unregistered.push(Open {
                        proposal: p.original,
                        account: p.account,
                    });
                }
                open.push(end);
            }
            reserve(&mut slots, p.original, p.mapped, p.instructions)?;
            proven.insert(p.original, p);
            Ok(())
        };
        check().map_err(|refusal| refusal.at(path))?;
    }
    let [closed, outcomes] = history.unexplained(rows, &proven)?;
    let mut refusals = [
        Refusal::unregistered(&unregistered),
        Refusal::outcomes(&outcomes),
        Refusal::closed(&closed),
    ]
    .into_iter()
    .flatten();
    match refusals.next() {
        Some(first) => Err(first.with(refusals)),
        None => Ok((slots, open)),
    }
}

const STORAGE: &str = "smart_contract_state";
const OPEN: &str = "an open multisig proposal: every one ends with the cut";

/// The proposals that end with the cut, for the collection of all rows that stay in the archive.
///
/// The key is the path of the row, then the deadline and the number of approvals, so the second
/// reader checks these two as well. A path of this store holds no space. The owner is the multisig account. One of its signers or a holder of its
/// role could open a proposal alone, so the old network did not check a signature of the account
/// itself. There is no undo row: a block A that changed a multisig row refuses the cut (1296).
///
/// # Errors
///
/// The first damaged row, as in the conversion of the same table.
pub(super) fn archived(old: &Old<'_>) -> Result<Vec<Archived>, Vec<String>> {
    old.world
        .get(STORAGE)
        .ok_or_else(|| Refusal::from(1104))
        .and_then(|storage| ended_rows(storage))
        .map_err(|refusal| vec![refusal.to_string()])
}

/// The rows of [`archived`] from the text of the table in the old snapshot.
fn ended_rows(storage: &str) -> Result<Vec<Archived>, Refusal> {
    let root = members(storage, 0..storage.len())?;
    let mut rows = Rows::new();
    let mut texts = BTreeMap::new();
    for (key, span) in members(storage, member(&root, "blocks")?)? {
        if key != "multisig" && !key.starts_with("multisig/") {
            continue;
        }
        let path: StatePath = key.parse().map_err(|_| 1291u32)?;
        let text = &storage[span];
        let bytes = norito::json::from_str(text).map_err(|_| 1291u32)?;
        rows.insert(path.clone(), bytes);
        texts.insert(path, text);
    }
    let (_, open) = reservations(&rows, None)?;
    Ok(open
        .into_iter()
        .map(|end| Archived {
            table: STORAGE,
            key: format!(
                "{} deadline_ms={} approvals={}",
                end.path, end.expires, end.approvals
            ),
            owner: end.account,
            why: OPEN,
            signed: false,
            undo: false,
            sha256: Archived::digest(texts[&end.path]),
            kept: false,
            detail: String::new(),
        })
        .collect())
}

fn reservation_digest(slots: &Reservations) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(RESERVATION_DOMAIN);
    for (id, (mapped, instructions)) in slots {
        h.update(id.as_ref());
        h.update(mapped.as_ref());
        h.update(instructions.as_ref());
    }
    h.finalize().into()
}

fn measure_reserved(slots: &Reservations) -> Checked<TairaReservationCommitment> {
    Ok(TairaReservationCommitment {
        count: u32::try_from(slots.len()).map_err(|_| 1307u32)?,
        sha256: reservation_digest(slots),
    })
}

pub(super) struct Evidence {
    originals: Rows,
    digest: [u8; 32],
    // Count and digest of the converted registry, printed for a comparison with another program.
    pub(super) registry: (u32, [u8; 32]),
    reserved: Reservations,
    table: TairaReservationCommitment,
}

impl Evidence {
    /// The value that the four validators sign with their choices for the cut.
    pub(super) fn commitment(&self) -> TairaReservationCommitment {
        self.table
    }
    pub(super) fn reservation_count(&self) -> usize {
        self.reserved.len() * 2
    }
    pub(super) fn recheck(&self) -> Checked<[u8; 32]> {
        if commitment(&self.originals)? != self.digest
            || measure_reserved(&self.reserved)? != self.commitment()
        {
            return Err(1295);
        }
        Ok(self.digest)
    }
}

// A correct reservation inventory alone cannot justify installing invented
// pending proposals, approvals, outcomes or a different multisig controller.
// Inspect both images of the commissioned target, including null tombstones. Only the
// reservations and the registry may stay. [`split`] and the comparison of all rows with
// the converted source decide which ones, and the signed value binds the reservations.
pub(super) fn verify_transition<'a>(
    rows: &Rows,
    mut undo: impl Iterator<Item = &'a StatePath>,
) -> Checked<()> {
    if undo.any(reserved) {
        return Err(1296);
    }
    // The original network has finished proposals, so an empty table is a lost table.
    if measure_taira_reservations(rows).map_err(|_| 1320u32)?.count == 0 {
        return Err(1320);
    }
    if rows.keys().any(|path| {
        reserved(path)
            && !path.as_ref().starts_with("multisig/reservation/")
            && !matches!(group(path), Ok("account" | "signatory"))
    }) {
        return Err(1321);
    }
    Ok(())
}

fn registrations(rows: &Rows) -> [usize; 2] {
    ["account", "signatory"].map(|name| rows.keys().filter(|k| group(k) == Ok(name)).count())
}

// Untouched historical rows have the same before and after images. The
// original signed donor remains authoritative for every one of them. Only
// the registry rows have an ordinary current representation. Keep the
// occurrence and outcome records in Evidence, with no conversion into
// executable instructions or fresh approvals. The reservations carry only
// occurrence and instruction hashes. Publication still needs governance.
// `time` is the time of block A. It only excludes a State from before the reviewed captures.
// A refusal is printed for the operator, with every reason that was found. On success the count
// and the digest of the converted registry are printed, for the comparison with another program.
pub(super) fn split<'a>(
    height: u64,
    time: u64,
    digest: [u8; 32],
    rows: &mut Rows,
    undo: impl Iterator<Item = &'a StatePath>,
    addresses: &BTreeMap<String, String>,
) -> Checked<Evidence> {
    let evidence = project(height, time, digest, rows, undo, addresses).map_err(|refusal| {
        eprintln!("{}", refusal.report());
        refusal.code
    })?;
    let (count, sha256) = evidence.registry;
    eprintln!("multisig_registry={count} sha256={}", hex::encode(sha256));
    Ok(evidence)
}

fn project<'a>(
    height: u64,
    time: u64,
    digest: [u8; 32],
    rows: &mut Rows,
    mut undo: impl Iterator<Item = &'a StatePath>,
    addresses: &BTreeMap<String, String>,
) -> Result<Evidence, Refusal> {
    verify_cut(height, time, digest)?;
    let touched = undo.find(|path| reserved(path)).map(Refusal::touched);
    let derived = derive(rows, addresses);
    if let Some(touched) = touched {
        // One more block cures this. The other reasons may stay, so name them too.
        return Err(touched.with(derived.err()));
    }
    let (evidence, mut target) = derived?;
    // No one can receive a reduced map on error. Both this projection and
    // its paired archive are dropped at the end of the diagnostic reader.
    rows.retain(|path, _| !reserved(path));
    rows.append(&mut target);
    Ok(evidence)
}

// The evidence and the multisig rows of the target. The source rows stay as they are.
fn derive(rows: &Rows, addresses: &BTreeMap<String, String>) -> Result<(Evidence, Rows), Refusal> {
    let originals: Rows = rows
        .iter()
        .filter(|(k, _)| reserved(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for path in originals.keys() {
        group(path).map_err(|code| Refusal::from(code).at(path))?;
    }
    let expected = commitment(&originals)?;
    let mut registry: Rows = originals
        .iter()
        .filter(|(k, _)| matches!(group(k), Ok("account" | "signatory")))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let refused = super::multisig_registry::convert(&mut registry, addresses)
        .err()
        .map(|code| {
            let unlisted = super::multisig_registry::unlisted(&originals, addresses);
            Refusal::registry(code, &unlisted)
        });
    // The proposals are checked even if the registry cannot be converted, so one run names the
    // reasons in both.
    let converted = refused.is_none().then_some(&registry);
    let inventory = match (reservations(&originals, converted), refused) {
        (Ok((inventory, _)), None) => inventory,
        (Ok(_), Some(refused)) => return Err(refused),
        (Err(found), refused) => return Err(found.with(refused)),
    };
    let registered = registrations(&originals);
    if registrations(&registry) != registered || registry.len() != registered.iter().sum::<usize>()
    {
        return Err(1297u32.into());
    }
    let measured = measure(registry.iter())?;
    let table = measure_reserved(&inventory)?;
    let locks = taira_reservation_rows(&inventory).map_err(|_| 1320u32)?;
    // The node measures the table with its own code. Both must agree before anybody signs.
    if measure_taira_reservations(&locks).map_err(|_| 1320u32)? != table {
        return Err(1307u32.into());
    }
    for (key, bytes) in locks {
        if registry.insert(key, bytes).is_some() {
            return Err(1320u32.into());
        }
    }
    verify_transition(&registry, std::iter::empty())?;
    let evidence = Evidence {
        originals,
        digest: expected,
        registry: measured,
        reserved: inventory,
        table,
    };
    Ok((evidence, registry))
}

#[cfg(test)]
#[path = "multisig_archive/rule_tests.rs"]
mod rule_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commissioned_cut_must_retain_all_reservations_in_both_images() {
        let mut rows = Rows::new();
        assert_eq!(verify_transition(&rows, std::iter::empty()), Err(1320));
        for name in [
            "account",
            "signatory",
            "reservation",
            "proposal",
            "approval-outcome",
        ] {
            let k = format!("multisig/{name}/unused").parse().unwrap();
            assert_eq!(verify_transition(&rows, std::iter::once(&k)), Err(1296));
        }
        rows.insert("multisig/reservation/invalid".parse().unwrap(), vec![0xff]);
        assert_eq!(verify_transition(&rows, std::iter::empty()), Err(1320));
    }

    #[test]
    fn both_occurrence_spellings_are_reserved_even_for_equal_instructions() {
        let [a, b, c, d, body] = [1, 2, 3, 4, 5].map(|n| Hash::new([n]));
        let mut slots = Reservations::new();
        reserve(&mut slots, a, b, body).unwrap();
        let first = reservation_digest(&slots);
        for (original, mapped) in [(a, b), (a, c), (c, b), (b, c), (c, a), (c, c)] {
            assert_eq!(
                reserve(&mut slots, original, mapped, Hash::new([8])),
                Err(1301)
            );
            assert_eq!(reservation_digest(&slots), first);
        }
        reserve(&mut slots, c, d, body).unwrap();
        let complete = reservation_digest(&slots);
        assert_ne!(complete, first);
        let mut reordered = Reservations::new();
        reserve(&mut reordered, c, d, body).unwrap();
        reserve(&mut reordered, a, b, body).unwrap();
        assert_eq!(reservation_digest(&reordered), complete);
        reordered.get_mut(&c).unwrap().1 = Hash::new([8]);
        assert_ne!(reservation_digest(&reordered), complete);
    }

    #[test]
    fn occurrence_identity_requires_taira_a_nonzero_nonce_and_the_exact_owner() {
        let net = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(
            Hash::from_marked_bytes(TAIRA_NETWORK_ID_V1).unwrap(),
        ));
        let other = NetworkId::from_genesis_hash(HashOf::from_untyped_unchecked(Hash::new([7])));
        let nonce = Nonce([1; 32]);
        let id = occurrence(net, 1_u8, nonce).unwrap();
        assert_ne!(occurrence(net, 2_u8, nonce), Ok(id));
        assert_ne!(occurrence(net, 1_u8, Nonce([2; 32])), Ok(id));
        assert_eq!(occurrence(other, 1_u8, nonce), Err(1299));
        assert_eq!(occurrence(net, 1_u8, Nonce([0; 32])), Err(1299));
    }

    #[test]
    fn archived_field_walk_rejects_incomplete_or_extended_records() {
        let valid = [1, 3, 2, 5, 6];
        assert_eq!(fields::<2>(&valid), Ok([&valid[1..2], &valid[3..5]]));
        assert_eq!(fields::<2>(&valid[..4]), Err(1298));
        assert_eq!(fields::<1>(&valid), Err(1298));
        assert_eq!(fields::<3>(&valid), Err(1298));
        assert_eq!(fields::<1>(&[0x81, 0, 3]), Err(1298));
    }

    #[test]
    fn terminal_and_approval_must_share_the_original_execution_receipt() {
        fn pack(parts: &[&[u8]]) -> Vec<u8> {
            let _layout = norito::core::WireLayoutGuard::enter(WireLayout::Compact);
            let mut out = Vec::new();
            for part in parts {
                norito::core::write_len_header_to_vec(&mut out, part.len() as u64);
                out.extend_from_slice(part);
            }
            out
        }
        fn wrap<T: norito::NoritoSerialize>(bare: &[u8]) -> Vec<u8> {
            norito::core::frame_bare_with_header_flags::<T>(bare, WireLayout::Compact.code())
                .unwrap()
        }
        let owner = &[5, 6];
        let fp = Hash::new(owner);
        let [proposal, entry, body] = [1, 2, 3].map(|x| Hash::new([x]));
        let id = pack(&[proposal.as_ref()]);
        // It ran at the time 1, before its deadline 2.
        let [closed, expires] = [1_u64, 2].map(u64::to_le_bytes);
        let value = pack(&[&[], &[], &id, &[], &[], &[], &expires, &[]]);
        let terminal = pack(&[owner, &id, body.as_ref(), &value, &[0; 4], &closed]);
        let height = 11_u64.to_le_bytes();
        let execution = wrap::<Execution>(&pack(&[&terminal, owner, &height, entry.as_ref()]));
        let outcome = |receipt: Hash| {
            wrap::<Outcome>(&pack(&[
                owner,
                owner,
                &id,
                body.as_ref(),
                &[0; 4],
                &height,
                receipt.as_ref(),
            ]))
        };
        let key = format!("{entry}/{fp}/{proposal}");
        let path = format!("multisig/proposal-terminal-execution/{key}")
            .parse()
            .unwrap();
        let state = format!("multisig/proposal-terminal/{fp}/{proposal}")
            .parse()
            .unwrap();
        let effect: StatePath = format!("multisig/approval-outcome/{key}").parse().unwrap();
        let mut rows = Rows::from([
            (state, wrap::<Terminal>(&terminal)),
            (effect.clone(), outcome(entry)),
        ]);
        let code = |history: &mut History, rows: &Rows| {
            history
                .execution(rows, &path, &execution)
                .err()
                .map(|refusal| refusal.code)
        };
        let mut history = History::default();
        assert_eq!(code(&mut history, &rows), None);
        assert_eq!(code(&mut history, &rows), Some(1304));
        rows.insert(effect.clone(), outcome(Hash::new([4])));
        assert_eq!(code(&mut History::default(), &rows), Some(1304));
        rows.remove(&effect);
        assert_eq!(code(&mut History::default(), &rows), Some(1300));
    }

    #[test]
    fn independent_key_value_framing_includes_path_and_payload() {
        let mut rows = Rows::new();
        rows.insert("multisig/proposal/b".parse().unwrap(), vec![255]);
        rows.insert("multisig/proposal/a".parse().unwrap(), vec![0, 7]);
        let expected: [u8; 32] =
            Sha256::digest(br#"[["multisig/proposal/a","0007"],["multisig/proposal/b","ff"]]"#)
                .into();
        assert_eq!(measure(rows.iter()), Ok((2, expected)));
        // Each store adds its name, a zero byte, its count and the digest of its rows.
        let mut all = DOMAIN.to_vec();
        for name in GROUPS {
            let (count, digest) = match name {
                "proposal" => (2_u32, expected),
                _ => (0, Sha256::digest(b"[]").into()),
            };
            all.extend_from_slice(name.as_bytes());
            all.push(0);
            all.extend_from_slice(&count.to_be_bytes());
            all.extend_from_slice(&digest);
        }
        assert_eq!(commitment(&rows), Ok(Sha256::digest(&all).into()));
        rows.insert("multisig/proposal-extra/a".parse().unwrap(), vec![0, 7]);
        assert_eq!(measure(rows.iter()), Err(1291));
        assert_eq!(commitment(&rows), Err(1291));
    }

    #[test]
    fn a_later_cut_is_accepted_only_with_consistent_rows() {
        // Deadline of the one proposal that nobody finished before the reviewed captures.
        const PROPOSAL_EXPIRY: u64 = 1_793_411_445_265;
        let snapshot = [7; 32];
        for (height, time) in [
            (EARLIEST, DONOR_TIME),
            (EARLIEST + 47, DONOR_TIME + 1),
            (u64::MAX, u64::MAX),
        ] {
            assert_eq!(verify_cut(height, time, snapshot), Ok(()));
        }
        for (height, time, snapshot) in [
            (EARLIEST - 1, DONOR_TIME, snapshot),
            (EARLIEST, DONOR_TIME - 1, snapshot),
            (EARLIEST, PROPOSAL_EXPIRY, snapshot),
            (EARLIEST, DONOR_TIME, [0; 32]),
        ] {
            assert_eq!(verify_cut(height, time, snapshot), Err(1290));
        }
        let key: StatePath = "multisig/proposal/a".parse().unwrap();
        let mut rows = Rows::from([(key.clone(), vec![1])]);
        let original = rows.clone();
        for (undo, code) in [(Some(&key), 1296), (None, 1298)] {
            assert_eq!(
                split(
                    EARLIEST + 72,
                    DONOR_TIME + 1,
                    snapshot,
                    &mut rows,
                    undo.into_iter(),
                    &BTreeMap::new()
                )
                .err(),
                Some(code)
            );
            assert_eq!(rows, original);
        }
    }
}
