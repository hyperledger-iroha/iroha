//! Offline custody of the signed pre-commitment multisig occurrences.
//!
//! The historical executor replay at both 22,436 and 22,457 independently
//! reconstructed all six complete stores. Its inputs were the authenticated
//! external transaction outcomes, not any replacement controller or an index
//! supplied with the candidate. No old vote is valid over a new identifier.
//! The archive is only an in-memory counterpart of the retained signed donor.
//! This module never provides a transaction, terminal effect or checkpoint.
use iroha_model_base::state_path::StatePath;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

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
    if height != 22_436
        || time <= PROPOSAL_EXPIRY
        || time != DONOR_TIME
        || hex::encode(digest) != DONOR
    {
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

pub(super) struct Evidence {
    originals: Rows,
    digest: [u8; 32],
}

impl Evidence {
    pub(super) fn recheck(&self) -> Checked<[u8; 32]> {
        if commitment(&self.originals)? != self.digest {
            return Err(1295);
        }
        Ok(self.digest)
    }
}

// Untouched historical rows have the same before and after images. The
// original signed donor remains authoritative for every one of them. Only
// the 109 registry rows have an ordinary current representation. Keep the
// 258 occurrence and outcome records in Evidence, with no conversion into
// executable instructions or fresh approvals. A separate governed archive,
// occurrence non-reuse rules and authenticated publication remain required.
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
    let evidence = Evidence {
        originals,
        digest: expected,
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
