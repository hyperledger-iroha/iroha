//! The reserved multisig names, derived a second time.
//!
//! An old multisig proposal has two names after the cut: the one from its old account bytes
//! and the one from the new account ID of the same owner. Both stay reserved for ever, so no
//! old proposal can run again. The converter derives this table while it converts the State.
//! This file derives it again from the old State alone and shares no reader with the
//! converter: it splits the old records by their lengths, without the old record types. Both
//! tables must be equal byte for byte before the four validators sign their digest.
//!
//! This file decides nothing about a proposal and never looks at its deadline. A proposal that
//! is still open at the cut ends with it (ruling 61), so its names are reserved like those of a
//! finished one. A test repeats the published example of one row and its digest.
use super::{Digest, Result, Sha256};
use crate::migration::producer::native::reconstruct::parts;
use iroha_adoption_import::taira_cut::ReservationTable;
use iroha_core::smartcontracts::isi::multisig::{
    TairaReservationCommitment, verify_taira_reservations,
};
use iroha_crypto::{Algorithm, Hash};
use iroha_data_model::{
    account::commitment::{AccountIdBytes, CommitmentMember},
    sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use iroha_model_base::state_path::StatePath;
use std::collections::BTreeMap;

type Id = [u8; 32];
/// Rows of the contract storage, by their path.
pub(super) type Rows = BTreeMap<String, Vec<u8>>;
/// Original name of a proposal to its new name and the hash of its instructions.
type Names = BTreeMap<Id, (Id, Id)>;

const ROOT: &str = "multisig";
const TABLE: &str = "multisig/reservation";
const DIGEST_DOMAIN: &[u8] = b"iroha:taira:multisig-reservations:v1\0";
const NAME_DOMAIN: &[u8] = b"iroha.multisig.proposal-occurrence.v1";
const ROW_TYPE: &str = "iroha_core::multisig::OccurrenceReservationV1";
const OLD_TYPES: &str = "iroha_executor_data_model::isi::multisig::";
const HEADER: usize = 40;
const DAMAGED: &str = "a multisig row of the old State is not one complete record";

/// The complete frame of one record in the canonical encoding.
fn frame(kind: &str, payload: &[u8]) -> Vec<u8> {
    let schema = Sha256::digest([b"norito:v1:type-name\0", kind.as_bytes()].concat());
    [
        b"NRT0\0\0".as_slice(),
        &schema[..16],
        &[0],
        &(payload.len() as u64).to_le_bytes(),
        &norito::crc64_fallback(payload).to_le_bytes(),
        &[2],
        payload,
    ]
    .concat()
}

/// The payload of one old record. Only the exact frame of its type is accepted.
fn payload<'a>(kind: &str, raw: &'a [u8]) -> Result<&'a [u8]> {
    let payload = raw.get(HEADER..).ok_or(DAMAGED)?;
    if frame(&format!("{OLD_TYPES}{kind}"), payload) != raw {
        return Err(DAMAGED.into());
    }
    Ok(payload)
}

/// Write each part after its length, seven bits at a time.
fn record(parts: &[&[u8]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for part in parts {
        let mut length = part.len();
        while length > 0x7f {
            bytes.push((length & 0x7f) as u8 | 0x80);
            length >>= 7;
        }
        bytes.push(length as u8);
        bytes.extend_from_slice(part);
    }
    bytes
}

/// Split a record into exactly its parts. A length has only one spelling.
fn split(mut bytes: &[u8]) -> Result<Vec<&[u8]>> {
    let whole = bytes;
    let mut parts = Vec::new();
    while !bytes.is_empty() {
        let mut length = 0;
        for shift in 0.. {
            let (&byte, rest) = bytes.split_first().ok_or(DAMAGED)?;
            bytes = rest;
            if shift == 5 {
                return Err(DAMAGED.into());
            }
            length |= usize::from(byte & 0x7f) << (7 * shift);
            if byte < 0x80 {
                break;
            }
        }
        let (part, rest) = bytes.split_at_checked(length).ok_or(DAMAGED)?;
        parts.push(part);
        bytes = rest;
    }
    if record(&parts) != whole {
        return Err(DAMAGED.into());
    }
    Ok(parts)
}

fn exactly<const N: usize>(bytes: &[u8]) -> Result<[&[u8]; N]> {
    split(bytes)?.try_into().map_err(|_| DAMAGED.into())
}

fn id(bytes: &[u8]) -> Result<Id> {
    bytes.try_into().map_err(|_| DAMAGED.into())
}

/// A counted list: its length in eight bytes, then each entry after its own length.
fn list(bytes: &[u8]) -> Result<Vec<&[u8]>> {
    let (count, entries) = bytes.split_first_chunk::<8>().ok_or(DAMAGED)?;
    let entries = split(entries)?;
    if entries.len() as u64 != u64::from_le_bytes(*count) {
        return Err(DAMAGED.into());
    }
    Ok(entries)
}

/// The account ID of the present line for the old controller bytes of a multisig account.
fn new_account(owner: &[u8]) -> Result<AccountIdBytes> {
    let policy = owner
        .strip_prefix(&1_u32.to_le_bytes())
        .ok_or("the owner of an old proposal is no multisig account")?;
    let [policy] = exactly(policy)?;
    let [version, threshold, members] = exactly(policy)?;
    let mut keys = Vec::new();
    for member in list(members)? {
        let [key, weight] = exactly(member)?;
        // The old release wrote a key as a list of single bytes, its algorithm first.
        let mut bytes = Vec::new();
        for byte in list(key)? {
            let [byte] = byte else {
                return Err(DAMAGED.into());
            };
            bytes.push(*byte);
        }
        let (&tag, key) = bytes.split_first().ok_or(DAMAGED)?;
        let algorithm = Algorithm::try_from(tag).map_err(|()| DAMAGED)?;
        let weight = u16::from_le_bytes(weight.try_into().map_err(|_| DAMAGED)?);
        keys.push((algorithm, key.to_vec(), weight));
    }
    let members: Vec<_> = keys
        .iter()
        .map(|(algorithm, key, weight)| CommitmentMember::new(*algorithm, key, *weight))
        .collect();
    let [version] = version else {
        return Err(DAMAGED.into());
    };
    let threshold = u16::from_le_bytes(threshold.try_into().map_err(|_| DAMAGED)?);
    AccountIdBytes::multisig(*version, threshold, &members)
        .map_err(|_| "the policy of an old multisig account is not valid".into())
}

/// The name of a proposal for these account bytes and this nonce.
fn name(account: &[u8], nonce: &[u8]) -> Id {
    let domain = record(&[NAME_DOMAIN]);
    Hash::new(record(&[&domain, &TAIRA_NETWORK_ID_V1, account, nonce])).into()
}

/// The parts of one old proposal that its two names and its instructions depend on.
struct Proposal<'a> {
    network: &'a [u8],
    owner: &'a [u8],
    nonce: &'a [u8],
    id: &'a [u8],
    hash: &'a [u8],
    instructions: &'a [u8],
}

impl Proposal<'_> {
    fn reserve(&self, path: &str, names: &mut Names) -> Result<Id> {
        let [stored] = exactly(self.id)?;
        let original = name(self.owner, self.nonce);
        let account = new_account(self.owner)?;
        let account = account.as_bytes();
        let mapped = name(
            &[
                (account.len() as u64).to_le_bytes().as_slice(),
                account.as_slice(),
            ]
            .concat(),
            self.nonce,
        );
        let instructions: Id = Hash::new(self.instructions).into();
        if self.network != TAIRA_NETWORK_ID_V1
            || id(stored)? != original
            || id(self.hash)? != instructions
            || !path.ends_with(&format!("/{}", hex::encode(original)))
        {
            return Err("an old multisig proposal does not match its own name".into());
        }
        let taken = |wanted: &Id| {
            names.contains_key(wanted) || names.values().any(|(mapped, _)| mapped == wanted)
        };
        if original == mapped || taken(&original) || taken(&mapped) {
            return Err("two old multisig proposals share a name".into());
        }
        names.insert(original, (mapped, instructions));
        Ok(original)
    }
}

/// Derive the table from the contract storage of the old State.
fn derive(rows: &Rows) -> Result<Names> {
    let mut names = Names::new();
    let mut finished = Vec::new();
    let mut executed = Vec::new();
    for (path, raw) in rows {
        let Some(rest) = path.strip_prefix(ROOT) else {
            continue;
        };
        if !rest.is_empty() && !rest.starts_with('/') {
            continue;
        }
        let kind = rest.split('/').nth(1).unwrap_or_default();
        match kind {
            // Registrations and votes name no proposal of their own.
            "account" | "signatory" | "approval-outcome" => {}
            "proposal" => {
                let bytes = payload("MultisigProposalState", raw)?;
                let [network, owner, nonce, id, hash, _, instructions, _, _, _] = exactly(bytes)?;
                Proposal {
                    network,
                    owner,
                    nonce,
                    id,
                    hash,
                    instructions,
                }
                .reserve(path, &mut names)?;
            }
            "proposal-terminal" => {
                payload("MultisigProposalTerminalState", raw)?;
                let (_, last) = path.rsplit_once('/').ok_or(DAMAGED)?;
                finished.push(last.to_owned());
            }
            "proposal-terminal-execution" => {
                let bytes = payload("MultisigProposalTerminalExecutionStateV1", raw)?;
                let [terminal, _, _, _] = exactly(bytes)?;
                let [owner, id, hash, value, _, _] = exactly(terminal)?;
                let [network, nonce, inner, _, instructions, _, _, _] = exactly(value)?;
                if inner != id {
                    return Err("an old multisig proposal does not match its own name".into());
                }
                let original = Proposal {
                    network,
                    owner,
                    nonce,
                    id,
                    hash,
                    instructions,
                }
                .reserve(path, &mut names)?;
                executed.push(hex::encode(original));
            }
            _ => return Err(format!("the old State holds an unknown multisig row: {path}").into()),
        }
    }
    finished.sort_unstable();
    executed.sort_unstable();
    if finished != executed {
        return Err("a finished multisig proposal has no record of its execution".into());
    }
    Ok(names)
}

/// The rows that the converted State must hold: two for each proposal, with equal bytes.
fn rows(names: &Names) -> Rows {
    let mut rows = Rows::new();
    for (original, (mapped, instructions)) in names {
        let row = frame(ROW_TYPE, &record(&[original, mapped, instructions]));
        rows.insert(format!("{TABLE}/{}", hex::encode(original)), row.clone());
        rows.insert(format!("{TABLE}/{}", hex::encode(mapped)), row);
    }
    rows
}

/// Count and digest, as the choices name them.
fn measure(names: &Names) -> Result<ReservationTable> {
    let mut digest = Sha256::new();
    digest.update(DIGEST_DOMAIN);
    for (original, (mapped, instructions)) in names {
        for id in [original, mapped, instructions] {
            digest.update(id);
        }
    }
    Ok(ReservationTable {
        count: u32::try_from(names.len())?,
        sha256: digest.finalize().into(),
    })
}

/// The rows at the State's height. The argument is the member `smart_contract_state`.
pub(super) fn current(table: &str) -> Result<Rows> {
    let table = parts(table)
        .map_err(|code| format!("the contract storage of a State is damaged ({code})"))?;
    let rows = table.get("blocks").ok_or("a State has no contract rows")?;
    Ok(norito::json::from_str(rows)?)
}

/// Derive the table from the rows of the old State and require that the converted State holds
/// exactly this table.
pub(super) fn verify(source: &Rows, converted: &Rows) -> Result<ReservationTable> {
    let names = derive(source)?;
    let found: Rows = converted
        .iter()
        .filter(|(path, _)| {
            path.strip_prefix(TABLE)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
        .map(|(path, row)| (path.clone(), row.clone()))
        .collect();
    if found != rows(&names) {
        return Err("the converter and the migration verifier reserve different names".into());
    }
    let table = measure(&names)?;
    // The node repeats this check with the signed value when it restores the State.
    let found = found
        .into_iter()
        .map(|(path, row)| Ok((path.parse::<StatePath>()?, row)))
        .collect::<Result<_>>()?;
    let signed = TairaReservationCommitment {
        count: table.count,
        sha256: table.sha256,
    };
    verify_taira_reservations(&found, &signed)
        .map_err(|_| "the node would refuse the reserved multisig names")?;
    Ok(table)
}

#[path = "multisig_table/registry.rs"]
pub(super) mod registry;

#[cfg(test)]
#[path = "multisig_table/tests.rs"]
mod tests;
