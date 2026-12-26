//! Offline custody of the signed pre-commitment multisig occurrences.
//!
//! The historical executor replay at both 22,436 and 22,457 independently
//! reconstructed all six complete stores. Its inputs were the authenticated
//! external transaction outcomes, not any replacement controller or an index
//! supplied with the candidate. No old vote is valid over a new identifier.
//! The archive is only an in-memory counterpart of the retained signed donor.
//! This module never provides a transaction, terminal effect or checkpoint.
use iroha_core::smartcontracts::isi::multisig::{
    taira_reservation_rows, verify_taira_reservations,
};
use iroha_crypto::{Hash, HashOf};
use iroha_data_model::{
    NetworkId, account::AccountController, sumeragi_finality::pq::TAIRA_NETWORK_ID_V1,
};
use iroha_model_base::state_path::StatePath;
use norito::core::WireLayout;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

type Rows = BTreeMap<StatePath, Vec<u8>>;
type Checked<T> = Result<T, u32>;

// In byte order. A change to even a single row or an additional proposal
// needs another independent reconstruction. The historical codec revision
// was a7a1655746f70c3972577d503cc6972c7602f4b1.
const GROUPS: [(&str, u32, &str); 6] = [
    (
        "account",
        41,
        "ca289b7a70d22f36c6218d1d36fe64311a55c5eb68bbb0c69f25f06c6637dd08",
    ),
    (
        "approval-outcome",
        85,
        "95e819543ba629f50fe350820c74070dd46c14c7c7e2786c651d4208aea9afa7",
    ),
    (
        "proposal",
        1,
        "836d847c919fa68f847ce1c049428af0f8a54615d37328b745c02b010d74625a",
    ),
    (
        "proposal-terminal",
        86,
        "67a60f2e1262561b6184fbebf6ace17e824a09ec0bd671316a015e54cdd3d64c",
    ),
    (
        "proposal-terminal-execution",
        86,
        "dab900f9ab2c2f83ef60e982ecaf04a8a24e9ac6ef92b56b597eb9c254d07e69",
    ),
    (
        "signatory",
        68,
        "c22813b5f79263ee54e8413b68a867b37e12a28baefed2281565f17cb7e16e14",
    ),
];
const DOMAIN: &[u8] = b"iroha:taira:historical-multisig:v1\0";
const DONOR: &str = "8e8b2b52ed9133cee76a90f5bb80015226a9c17cf53c0dc7fc5bc99ec1e38289";
// H698 never reached a terminal state. Its nested cancellation expired
// before the authenticated cut. H6693 canceled H6620 and finalized H6639.
// There are 85 finalizations, one cancellation, and no terminal expiry.
const PROPOSAL_EXPIRY: u64 = 1_793_411_445_265;
const DONOR_TIME: u64 = 1_797_808_764_231;

fn verify_cut(height: u64, time: u64, digest: [u8; 32]) -> Checked<()> {
    // The later signed donor has identical commitments for all six
    // multisig groups. Do not generalise its clock or digest to other cuts.
    let expected = match (height, time) {
        (22_436, DONOR_TIME) => DONOR,
        (22_483, 1_797_925_265_155) => {
            "a89a9c8e4c06f67320e0383ff6514eb04c13f3f398c524d8fa57590fcf16e1b2"
        }
        _ => return Err(1290),
    };
    if time <= PROPOSAL_EXPIRY || hex::encode(digest) != expected {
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
        || !GROUPS.iter().any(|(candidate, _, _)| name == *candidate)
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
        if value.is_empty() || value.len() > 8 << 20 {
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

fn commitment(rows: &Rows) -> Checked<[u8; 32]> {
    if rows.len() != 367 {
        return Err(1293);
    }
    for key in rows.keys() {
        group(key)?;
    }
    let mut result = Sha256::new();
    result.update(DOMAIN);
    for (name, count, digest) in GROUPS {
        let (n, hash) = measure(rows.iter().filter(|(path, _)| group(path) == Ok(name)))?;
        if n != count || hex::encode(hash) != digest {
            return Err(1294);
        }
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
// Independently replayed over all 87 proposals. Sort by original ID,
// then append the mapped ID and unchanged instruction hash to each ID.
// This pin checks the conversion. It grants no authority to publish it.
const RESERVATION_SHA256: &str = "1c902f6479790bdfaf556de7013676f82d94aa1b2dd78ba1d92a89315ba74bde";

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

fn fields<const N: usize>(mut raw: &[u8]) -> Checked<[&[u8]; N]> {
    let mut fields = [&[][..]; N];
    for field in &mut fields {
        let (len, skip) =
            norito::core::read_len_from_slice_with_flags(raw, WireLayout::Compact.code())
                .map_err(|_| 1298u32)?;
        (*field, raw) = raw
            .get(skip..)
            .and_then(|rest| rest.split_at_checked(len))
            .ok_or(1298u32)?;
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

fn lookup<'a>(rows: &'a Rows, key: &str) -> Checked<&'a [u8]> {
    let path = key.parse::<StatePath>().map_err(|_| 1300u32)?;
    rows.get(&path).map(Vec::as_slice).ok_or(1300)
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

type Anchor = (Hash, Hash, u64);

#[derive(Default)]
struct History {
    approved: BTreeSet<Anchor>,
    canceled: Option<Anchor>,
}

struct Original<'a> {
    network: &'a [u8],
    owner: &'a [u8],
    nonce: &'a [u8],
    id: &'a [u8],
    hash: &'a [u8],
    body: &'a [u8],
}

impl History {
    fn execution<'a>(
        &mut self,
        rows: &Rows,
        path: &StatePath,
        raw: &'a [u8],
    ) -> Checked<Original<'a>> {
        let [terminal, entry_owner, height, receipt] = fields(frame::<Execution>(raw)?)?;
        let [owner, id, hash, value, status, _] = fields(terminal)?;
        let [network, nonce, inner, _, body, _, _, _] = fields(value)?;
        if inner != id || owner != entry_owner {
            return Err(1302);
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
            return Err(1303);
        }
        let anchor = (entry, fingerprint, exact::<u64>(height)?);
        match exact::<u32>(status)? {
            0 => {
                let result =
                    frame::<Outcome>(lookup(rows, &format!("multisig/approval-outcome/{key}"))?)?;
                let expected = [owner, owner, id, hash, &[0; 4], height, receipt];
                if fields::<7>(result)? != expected || !self.approved.insert(anchor) {
                    return Err(1304);
                }
            }
            // The only cancellation shares its entrypoint, account and height
            // with the approved wrapper. It has no separate approval outcome.
            1 if anchor.2 == 6693 && self.canceled.is_none() => self.canceled = Some(anchor),
            _ => return Err(1304),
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
}

fn reservations(rows: &Rows, registry: &Rows) -> Checked<Reservations> {
    let mut slots = Reservations::new();
    let mut history = History::default();
    for (path, raw) in rows {
        // The pending proposal expired before the cut without a terminal effect.
        let kind = group(path)?;
        let p = match kind {
            "proposal" => {
                let [network, owner, nonce, id, hash, _, body, _, expires, _] =
                    fields(frame::<Pending>(raw)?)?;
                if exact::<u64>(expires)? != PROPOSAL_EXPIRY {
                    return Err(1302);
                }
                Original {
                    network,
                    owner,
                    nonce,
                    id,
                    hash,
                    body,
                }
            }
            "proposal-terminal-execution" => history.execution(rows, path, raw)?,
            _ => continue,
        };
        let controller = exact::<AccountController>(p.owner)?;
        let projected = controller.account_id().map_err(|_| 1305u32)?;
        let native = HashOf::try_new(&projected).map_err(|_| 1305u32)?;
        let old = Hash::new(p.owner);
        lookup(rows, &format!("multisig/account/{old}"))?;
        lookup(registry, &format!("multisig/account/{native}"))?;
        let network = exact::<NetworkId>(p.network)?;
        let nonce = exact::<Nonce>(p.nonce)?;
        let original = occurrence(network, controller, nonce)?;
        let mapped = occurrence(network, projected, nonce)?;
        let instructions = Hash::new(p.body);
        let [outer] = fields(p.id)?;
        if exact::<Hash>(outer)? != original
            || exact::<Hash>(p.hash)? != instructions
            || (kind == "proposal"
                && path.as_ref() != format!("multisig/proposal/{old}/{original}"))
        {
            return Err(1305);
        }
        reserve(&mut slots, original, mapped, instructions)?;
    }
    if slots.len() != 87
        || history.approved.len() != 85
        || !history
            .canceled
            .is_some_and(|key| history.approved.contains(&key))
    {
        return Err(1306);
    }
    if hex::encode(reservation_digest(&slots)) != RESERVATION_SHA256 {
        return Err(1307);
    }
    Ok(slots)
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

pub(super) struct Evidence {
    originals: Rows,
    digest: [u8; 32],
    reserved: Reservations,
}

impl Evidence {
    pub(super) fn reservation_count(&self) -> usize {
        self.reserved.len() * 2
    }
    pub(super) fn recheck(&self) -> Checked<[u8; 32]> {
        if commitment(&self.originals)? != self.digest
            || hex::encode(reservation_digest(&self.reserved)) != RESERVATION_SHA256
        {
            return Err(1295);
        }
        Ok(self.digest)
    }
}

// Commitment to the 41 native registrations and 68 reverse indices projected
// from the six pinned stores and decoded with current executor types. It is
// specific to this cut. A later ordinary block can change these registrations.
const REGISTRY_SHA256: &str = "5fc77e8fffc9bab5fb00e3f193e6da85c41cce8de80054d56538179fa43e0472";

// A correct reservation inventory alone cannot justify installing invented
// pending proposals, approvals, outcomes or a different multisig controller.
// Inspect both images of the commissioned target, including null tombstones.
pub(super) fn verify_transition<'a>(
    rows: &Rows,
    mut undo: impl Iterator<Item = &'a StatePath>,
) -> Checked<()> {
    if undo.any(reserved) {
        return Err(1296);
    }
    verify_taira_reservations(rows).map_err(|_| 1320u32)?;
    let (count, digest) = measure(rows.iter().filter(|(path, _)| {
        reserved(path) && !path.as_ref().starts_with("multisig/reservation/")
    }))?;
    if count != 109 || hex::encode(digest) != REGISTRY_SHA256 {
        return Err(1321);
    }
    Ok(())
}

// Untouched historical rows have the same before and after images. The
// original signed donor remains authoritative for every one of them. Only
// the 109 registry rows have an ordinary current representation. Keep the
// 258 occurrence and outcome records in Evidence, with no conversion into
// executable instructions or fresh approvals. The 174 reservations carry
// only occurrence and instruction hashes. Publication still needs governance.
pub(super) fn split<'a>(
    height: u64,
    time: u64,
    digest: [u8; 32],
    rows: &mut Rows,
    undo: impl Iterator<Item = &'a StatePath>,
    addresses: &BTreeMap<String, String>,
) -> Checked<Evidence> {
    verify_cut(height, time, digest)?;
    if undo.into_iter().any(reserved) {
        return Err(1296);
    }
    let originals: Rows = rows
        .iter()
        .filter(|(k, _)| reserved(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let expected = commitment(&originals)?;
    let mut registry: Rows = originals
        .iter()
        .filter(|(k, _)| matches!(group(k), Ok("account" | "signatory")))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    super::multisig_registry::convert(&mut registry, addresses)?;
    if registry.len() != 109
        || registry
            .keys()
            .any(|k| !matches!(group(k), Ok("account" | "signatory")))
    {
        return Err(1297);
    }
    let inventory = reservations(&originals, &registry)?;
    let locks = taira_reservation_rows(&inventory).map_err(|_| 1320u32)?;
    for (key, bytes) in locks {
        if registry.insert(key, bytes).is_some() {
            return Err(1320);
        }
    }
    verify_transition(&registry, std::iter::empty())?;
    let evidence = Evidence {
        originals,
        digest: expected,
        reserved: inventory,
    };
    // No one can receive a reduced map on error. Both this projection and
    // its paired archive are dropped at the end of the diagnostic reader.
    rows.retain(|path, _| !reserved(path));
    rows.append(&mut registry);
    Ok(evidence)
}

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
        let value = pack(&[&[], &[], &id, &[], &[], &[], &[], &[]]);
        let terminal = pack(&[owner, &id, body.as_ref(), &value, &[0; 4], &[]]);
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
        let mut history = History::default();
        history.execution(&rows, &path, &execution).unwrap();
        assert_eq!(
            history.execution(&rows, &path, &execution).err(),
            Some(1304)
        );
        rows.insert(effect.clone(), outcome(Hash::new([4])));
        assert_eq!(
            History::default().execution(&rows, &path, &execution).err(),
            Some(1304)
        );
        rows.remove(&effect);
        assert_eq!(
            History::default().execution(&rows, &path, &execution).err(),
            Some(1300)
        );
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
        assert_eq!(commitment(&rows), Err(1293));
        rows.insert("multisig/proposal-extra/a".parse().unwrap(), vec![0, 7]);
        assert_eq!(measure(rows.iter()), Err(1291));
    }

    #[test]
    fn no_split_on_an_unknown_cut_or_unverified_undo_or_missing_original() {
        let pin = hex::decode(DONOR).unwrap().try_into().unwrap();
        assert_eq!(verify_cut(22_436, DONOR_TIME, pin), Ok(()));
        let later = hex::decode("a89a9c8e4c06f67320e0383ff6514eb04c13f3f398c524d8fa57590fcf16e1b2")
            .unwrap()
            .try_into()
            .unwrap();
        let clock = 1_797_925_265_155;
        assert_eq!(verify_cut(22_483, clock, later), Ok(()));
        for (h, t, d) in [
            (22_483, clock, pin),
            (22_436, DONOR_TIME, later),
            (22_483, DONOR_TIME, later),
            (22_482, clock, later),
        ] {
            assert_eq!(verify_cut(h, t, d), Err(1290));
        }
        for (height, time, hash) in [
            (22_436, PROPOSAL_EXPIRY, pin),
            (22_436, DONOR_TIME - 1, pin),
            (22_457, DONOR_TIME, pin),
            (22_436, DONOR_TIME, [0; 32]),
        ] {
            assert_eq!(verify_cut(height, time, hash), Err(1290));
        }
        let key: StatePath = "multisig/proposal/a".parse().unwrap();
        let mut rows = Rows::from([(key.clone(), vec![1])]);
        let original = rows.clone();
        for (undo, code) in [(Some(&key), 1296), (None, 1293)] {
            assert_eq!(
                split(
                    22_436,
                    DONOR_TIME,
                    pin,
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
