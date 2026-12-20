//! Extra checks for the two retained Taira BPNG recovery snapshots.
//!
//! The signed December server and QR31 application bind the same 19 public
//! authority aliases. Successful direct instructions at 47 and 48 reconstruct
//! the immutable registration and installation. The complete row digest is
//! an independently selected aggregate from both signed donor inventories.
//! Also require the complete holder map and every alias including non-authorities.
//! It is not a replacement for authenticating the complete predecessor World.

use std::collections::BTreeMap;

use iroha_data_model::kagemusha::KagemushaWalletLedgerKeyV1 as Key;
use sha2::{Digest as _, Sha256};

use super::{BpngError, BpngState, PREFIX, Quantity, SCALE, TairaCheckpoint};
use crate::predecessor::predecessor_i105;

// (Height, block, published World as committed by the original successor).
// In particular, the executed root at 22_411 is not its published World.
const CUTS: [(u64, &str, &str); 2] = [
    (
        22_397,
        "748b57ff4d03e11b00c5f345fe09550c32651eeb50d322dedd662834734c1239",
        "5704444c9bb4c97dadd4f3f4ba81ec5f4d5abb121d3c632fefd05cf693344722",
    ),
    (
        22_411,
        "f8368f116da0a56f404a7252cd5590a3d43383c3d864c7c7fc2001cbaacf0dc7",
        "5bfb8016b5a44164e2f499f88000f87226226e7dc2573b09b83b1e8f44823bb8",
    ),
];
const AUTHORITY_SHA: &str = "891876eeae41ffed45405cf6a5a458ac09a95e33178a8f7080e90bb12524de7b";
const ALIASES_SHA: &str = "520f435824fd3f32917f3ea5f5f457517b29bc9cad73bf9e41912506242b33be";
const KINA_SHA: &str = "f82affe6c3ea9c98fa25cdd74c4a1707ab4afd6b395e2ba2fab56d85039d25e4";
const SCHEME: &str = "b4c7d928684aa6b9fb715f6e67615a251b6dc0b40befdafc473d7f2c1874cddc";
const ASSET: &str = "4370a5fdc090d96cb356b97ac5174fab3dd6e696baf946f1e5cb3a16fdff750a";
const REGISTER_SHA: &str = "36f7e8f4a06f2d4b23e9dad4c5bcd5c53441bc41f52e462202fc1dbd35a4531a";
const INSTALL_SHA: &str = "8444ebac9092da153e349a30c5dead9a990d74996876b96fade0d22dce55c627";
const WALLET_SHA: &str = "902f146ff88878844d6498e20f6b1bef65b53c9e90098340bfd27020503a7683";

/// A relabelled block or root cannot fall through to generic projection checks.
pub(super) fn selected(anchor: &TairaCheckpoint) -> Result<bool, BpngError> {
    let block = hex::encode(anchor.block_hash);
    let root = hex::encode(anchor.world_root);
    for (height, hash, world) in CUTS {
        if anchor.height == height || block == hash || root == world {
            return if anchor.height == height && block == hash && root == world {
                Ok(true)
            } else {
                Err(BpngError::Checkpoint)
            };
        }
    }
    Ok(false)
}

pub(super) fn registration_key() -> Result<Key, BpngError> {
    let (mut scheme, mut asset) = ([0; 32], [0; 32]);
    hex::decode_to_slice(SCHEME, &mut scheme).map_err(|_| BpngError::Wallet)?;
    hex::decode_to_slice(ASSET, &mut asset).map_err(|_| BpngError::Wallet)?;
    Ok(Key::from_parts(1, scheme, asset, [0; 32]))
}

// The parent has checked the exact alias set, 15 distinct controllers and
// canonical, prefix-369 retired I105 literals. Hash their original UTF-8 bytes.
fn authority_digest(authorities: &[(&str, &str)]) -> String {
    let mut ordered = authorities.to_vec();
    ordered.sort_unstable();
    let mut digest = Sha256::new();
    digest.update(b"bpng.taira-authorities.v1\0");
    for (name, account) in ordered {
        digest.update(name.as_bytes());
        digest.update(b"\t");
        digest.update(account.as_bytes());
        digest.update(b"\n");
    }
    hex::encode(digest.finalize())
}

// The donor commits the sorted raw 97-byte keys and complete original values,
// including the Norito header. Integers in this transcript are 64-bit big endian.
fn wallet_digest(rows: &BTreeMap<Key, &[u8]>) -> String {
    let mut digest = Sha256::new();
    digest.update(b"bpng.taira.wallet-rows.v1\0");
    digest.update((rows.len() as u64).to_be_bytes());
    for (key, value) in rows {
        let (kind, scheme, owner, entry) = key.components();
        digest.update([kind]);
        digest.update(scheme);
        digest.update(owner);
        digest.update(entry);
        digest.update((value.len() as u64).to_be_bytes());
        digest.update(value);
    }
    hex::encode(digest.finalize())
}

fn immutable_rows() -> Result<[(Key, usize, &'static str); 2], BpngError> {
    let registration = registration_key()?;
    let (_, scheme, _, _) = registration.components();
    Ok([
        (registration, 370, REGISTER_SHA),
        (
            Key::from_parts(14, scheme, scheme, [0; 32]),
            479_509,
            INSTALL_SHA,
        ),
    ])
}

/// Authenticate the two public wallet originals at the signed execution cut
/// at 22,412. Compare full keys and values to the registration and installation
/// from 47 and 48. This does not cover mutable wallet rows or service databases.
///
/// # Errors
/// Rejects another proof, any failed witness or a different installed original.
pub fn verify_immutable_wallet_records(wire: &[u8]) -> Result<(), BpngError> {
    use norito::codec::{decode_adaptive, encode_adaptive};
    let proof = crate::taira_proofs::WALLET
        .authenticate(wire)
        .map_err(|_| BpngError::Wallet)?;
    for (row, (key, len, digest)) in proof.rows.iter().zip(immutable_rows()?) {
        if row.position.table != "world.kagemusha_wallet_ledger"
            || row.position.key != encode_adaptive(&key)
        {
            return Err(BpngError::Wallet);
        }
        let value = row.value.as_deref().ok_or(BpngError::Wallet)?;
        let bytes: Vec<u8> = decode_adaptive(value).map_err(|_| BpngError::Wallet)?;
        if bytes.len() != len
            || hex::encode(Sha256::digest(&bytes)) != digest
            || encode_adaptive(&bytes) != value
        {
            return Err(BpngError::Wallet);
        }
    }
    Ok(())
}

fn check_wallet(registration: Key, wallet: &[(Key, Vec<u8>)]) -> Result<(), BpngError> {
    if registration != registration_key()? || wallet.len() != 164 {
        return Err(BpngError::Wallet);
    }
    let mut rows = BTreeMap::new();
    for (key, bytes) in wallet {
        if bytes.is_empty() || rows.insert(*key, bytes.as_slice()).is_some() {
            return Err(BpngError::Wallet);
        }
    }
    for (key, len, expected) in immutable_rows()? {
        let bytes = rows.get(&key).ok_or(BpngError::Wallet)?;
        if bytes.len() != len || hex::encode(Sha256::digest(bytes)) != expected {
            return Err(BpngError::Wallet);
        }
    }
    if wallet_digest(&rows) != WALLET_SHA {
        return Err(BpngError::Wallet);
    }
    Ok(())
}

fn check_coverage(aliases: &[(String, Vec<u8>)], holders: usize) -> Result<(), BpngError> {
    if aliases.len() != 899
        || aliases.iter().any(|(name, _)| {
            !matches!(name.split_once('@'), Some((label, "bpng" | "mibank.bpng"))
                if !label.is_empty() && !label.contains(['\t', '\r', '\n']))
        })
    {
        return Err(BpngError::Authority);
    }
    if holders != 9 {
        return Err(BpngError::Balance);
    }
    Ok(())
}

// Match the controller's taira-preservation.py inventory of the original
// prefix-369 literals. Sort by UTF-8 key, then frame both fields with u64be.
// Compare privately. No per-account hashes or amounts leave either reader.
fn bindings(domain: &[u8], rows: &BTreeMap<String, String>) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(domain);
    h.update((rows.len() as u64).to_be_bytes());
    for (key, value) in rows {
        for field in [key, value] {
            h.update((field.len() as u64).to_be_bytes());
            h.update(field.as_bytes());
        }
    }
    h.finalize().into()
}

fn minor_units(value: &Quantity) -> Result<String, BpngError> {
    let padding = SCALE.checked_sub(value.scale()).ok_or(BpngError::Balance)?;
    let mut cents = value.mantissa().to_string();
    if !value.is_zero() {
        cents.extend(std::iter::repeat_n('0', padding as usize));
    }
    Ok(cents)
}

fn kina_digest(owner: String, supply: String, holdings: &BTreeMap<String, String>) -> String {
    let mut h = Sha256::new();
    h.update(bindings(
        b"bpng.taira.kina-owner.v1\0",
        &BTreeMap::from([(owner, supply)]),
    ));
    h.update(bindings(b"bpng.taira.kina-holdings.v1\0", holdings));
    hex::encode(h.finalize())
}

/// Call only after the complete retired IDs pass the native controller check.
pub(super) fn check_accounts(source: &BpngState<Vec<u8>>) -> Result<(), BpngError> {
    let literal = |old: &[u8]| predecessor_i105(old, PREFIX);
    let mut aliases = BTreeMap::new();
    for (key, owner) in &source.aliases {
        if aliases.insert(key.clone(), literal(owner)).is_some() {
            return Err(BpngError::Authority);
        }
    }
    if hex::encode(bindings(b"bpng.taira.all-aliases.v1\0", &aliases)) != ALIASES_SHA {
        return Err(BpngError::Authority);
    }
    let mut holdings = BTreeMap::new();
    for (_, owner, _, amount) in &source.balances {
        if holdings
            .insert(literal(owner), minor_units(amount)?)
            .is_some()
        {
            return Err(BpngError::Balance);
        }
    }
    if kina_digest(
        literal(&source.owner),
        minor_units(&source.supply)?,
        &holdings,
    ) != KINA_SHA
    {
        return Err(BpngError::Balance);
    }
    Ok(())
}

/// The generic reader independently checks uniqueness, alias resolution,
/// controller custody, global balance buckets, precision and exact supply.
pub(super) fn check(
    authorities: &[(&str, &str)],
    registration: Key,
    source: &BpngState<Vec<u8>>,
) -> Result<(), BpngError> {
    if authority_digest(authorities) != AUTHORITY_SHA {
        return Err(BpngError::Authority);
    }
    check_coverage(&source.aliases, source.balances.len())?;
    check_wallet(registration, &source.wallet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immutable_wallet_proof_binds_both_kinds_and_rejects_substitution() {
        let [registration, installation] = immutable_rows().unwrap();
        assert_eq!(registration.0, registration_key().unwrap());
        assert_eq!(installation.0.components().0, 14);
        assert_eq!(installation.0.components().1, registration.0.components().1);
        assert_ne!(registration.0, installation.0);
        assert_eq!(
            verify_immutable_wallet_records(&vec![0; 482_086]),
            Err(BpngError::Wallet)
        );
    }

    #[test]
    fn full_bindings_and_individual_amounts_match_independent_vectors() {
        let aliases = BTreeMap::from([("あ".into(), "b".into()), ("a".into(), "ab".into())]);
        assert_eq!(
            hex::encode(bindings(b"bpng.taira.all-aliases.v1\0", &aliases)),
            "3749cbccac031cf13462ed529194382fc2abb99345a36811e3d310630605733c"
        );
        let amounts = BTreeMap::from([("a".into(), "100".into()), ("あ".into(), "1".into())]);
        let expected = "679c94296ee5a94818b7809dea9f68714b317993c7eca4eda4e858a361681bdf";
        assert_eq!(kina_digest("あ".into(), "101".into(), &amounts), expected);
        assert_ne!(kina_digest("a".into(), "101".into(), &amounts), expected);
        let shifted = BTreeMap::from([("a".into(), "99".into()), ("あ".into(), "2".into())]);
        assert_ne!(kina_digest("あ".into(), "101".into(), &shifted), expected);
        for (input, expected) in [
            ("1", "100"),
            ("0.1", "10"),
            ("0.01", "1"),
            ("18446744073709551616.29", "1844674407370955161629"),
        ] {
            assert_eq!(minor_units(&input.parse().unwrap()).unwrap(), expected);
        }
        assert_eq!(
            minor_units(&"1.001".parse().unwrap()),
            Err(BpngError::Balance)
        );
    }

    #[test]
    fn coverage_requires_both_scopes_and_exact_holder_count() {
        let mut aliases: Vec<_> = (0..899)
            .map(|i| (format!("subject-{i}@bpng"), vec![]))
            .collect();
        aliases[0].0 = "subject@mibank.bpng".into();
        assert_eq!(check_coverage(&aliases, 9), Ok(()));
        assert_eq!(
            check_coverage(&aliases[..898], 9),
            Err(BpngError::Authority)
        );
        for holders in [8, 10] {
            assert_eq!(check_coverage(&aliases, holders), Err(BpngError::Balance));
        }
        for bad in ["@bpng", "new@other.bpng", "a@b@bpng", "a\nb@bpng"] {
            aliases[0].0 = bad.into();
            assert_eq!(check_coverage(&aliases, 9), Err(BpngError::Authority));
        }
    }

    #[test]
    fn authority_transcript_uses_sorted_names_and_exact_utf8() {
        let rows = [("z@mibank.bpng", "B"), ("a@bpng", "あ")];
        // Independent hashlib vector including a multibyte UTF-8 literal.
        assert_eq!(
            authority_digest(&rows),
            "a72d4148f9319a4a8ef37abe8d7746321828a66a94451300871bdc6d08cb1380"
        );
        assert_eq!(
            authority_digest(&rows),
            authority_digest(&[rows[1], rows[0]])
        );
        assert_ne!(
            authority_digest(&rows),
            authority_digest(&[("z@mibank.bpng", "あ"), ("a@bpng", "B")])
        );
    }

    #[test]
    fn wallet_transcript_covers_raw_key_length_and_every_original_byte() {
        let key = |kind| Key::from_parts(kind, [42; 32], [kind; 32], [0; 32]);
        let mut rows = BTreeMap::from([(key(14), &[3, 4, 5][..]), (key(1), &[1, 2][..])]);
        // Independent hashlib vector using the original 97-byte key order.
        let expected = "cfe4e4fc4daea5de42b13d1bf1b84a7c1f8cbead90c576ee068fd2568cbdebcf";
        assert_eq!(wallet_digest(&rows), expected);
        rows.insert(key(14), &[3, 4, 6]);
        assert_ne!(wallet_digest(&rows), expected);
        rows.insert(key(14), &[3, 4]);
        assert_ne!(wallet_digest(&rows), expected);
        rows.remove(&key(14));
        rows.insert(key(13), &[3, 4, 5]);
        assert_ne!(wallet_digest(&rows), expected);
    }

    #[test]
    fn matching_count_does_not_permit_replacing_an_immutable_record() {
        let registration = registration_key().unwrap();
        let (kind, scheme, asset, entry) = registration.components();
        assert_eq!(
            (kind, hex::encode(scheme), hex::encode(asset), entry),
            (1, SCHEME.to_owned(), ASSET.to_owned(), [0; 32])
        );
        let installation = Key::from_parts(14, scheme, scheme, [0; 32]);
        let mut rows: Vec<_> = (1..=162)
            .map(|i| (Key::from_parts(4, scheme, [i; 32], [0; 32]), vec![i]))
            .collect();
        rows.push((registration, vec![0; 370]));
        rows.push((installation, vec![0; 479_509]));
        assert_eq!(check_wallet(registration, &rows), Err(BpngError::Wallet));
        assert_eq!(check_wallet(installation, &rows), Err(BpngError::Wallet));
        rows[0].0 = registration;
        assert_eq!(check_wallet(registration, &rows), Err(BpngError::Wallet));
        rows.pop();
        assert_eq!(check_wallet(registration, &rows), Err(BpngError::Wallet));
    }
}
