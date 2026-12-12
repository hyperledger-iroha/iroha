//! Faucet claim marker re-derivation (section 9.3.4).

use iroha_crypto::{Algorithm, KeyPair, PublicKey};
use iroha_data_model::account::{MultisigMember, MultisigPolicy};

use super::*;
use crate::{AdoptionRekey, commitment_of_controller, predecessor::predecessor_controller};

/// The account table of `authorities`, as the import builds it from State.
fn table_of(authorities: &[AccountController]) -> AccountTable {
    AdoptionRekey::new()
        .account_table(
            authorities
                .iter()
                .map(|authority| predecessor_id_bytes(authority).expect("a retired ID")),
            0x02F1,
        )
        .expect("a table")
}

fn key(algorithm: Algorithm, seed: u8) -> PublicKey {
    KeyPair::from_seed(vec![seed; 32], algorithm)
        .public_key()
        .clone()
}

fn first_transaction(byte: u8) -> HashOf<SignedTransaction> {
    HashOf::from_untyped_unchecked(Hash::prehashed([byte; 32]))
}

fn predecessor_value(
    marker_version: u64,
    authority: &AccountController,
    semantic_hash: [u8; 32],
    first: u8,
) -> Vec<u8> {
    norito::codec::Encode::encode(&PredecessorRecord {
        marker_version,
        authority: authority.clone(),
        semantic_hash,
        first_transaction_hash: first_transaction(first),
    })
}

/// A row as the predecessor's faucet wrote it.
fn predecessor_row(
    authority: &AccountController,
    semantic_hash: [u8; 32],
    first: u8,
) -> (String, Vec<u8>) {
    (
        faucet_claim_marker_path(&norito::codec::Encode::encode(authority), &semantic_hash),
        predecessor_value(
            FAUCET_CLAIM_MARKER_VERSION_V1,
            authority,
            semantic_hash,
            first,
        ),
    )
}

fn authorities() -> Vec<AccountController> {
    let policy = MultisigPolicy::new(
        2,
        vec![
            MultisigMember::new(key(Algorithm::Ed25519, 3), 1).expect("a member"),
            MultisigMember::new(key(Algorithm::Secp256k1, 4), 1).expect("a member"),
        ],
    )
    .expect("a policy");
    vec![
        AccountController::single(key(Algorithm::Ed25519, 1)),
        AccountController::single(key(Algorithm::Ed25519, 2)),
        AccountController::single(key(Algorithm::Secp256k1, 5)),
        AccountController::multisig(policy),
    ]
}

/// After adoption the node derives the marker path from the re-keyed
/// authority's `AccountId`; it must find the claim consumed, under that path
/// only, with the record naming the new ID.
#[test]
fn a_consumed_faucet_claim_stays_consumed_after_re_keying() {
    let rekey = table_of(&authorities());
    let mut rows = Vec::new();
    let mut claims = Vec::new();
    for (index, authority) in authorities().iter().enumerate() {
        for semantic in [[0x11; 32], [0x22; 32]] {
            let first = u8::try_from(index).expect("few authorities");
            let row = predecessor_row(authority, semantic, first);
            claims.push((authority.clone(), semantic, first, row.0.clone()));
            rows.push(row);
        }
    }
    let adopted = rekey
        .rekey_faucet_claim_markers(rows.clone())
        .expect("every marker is carried");
    assert_eq!(adopted.len(), rows.len(), "one row per consumed claim");
    for (authority, semantic, first, old_path) in claims {
        let new_id = commitment_of_controller(&authority).expect("a commitment");
        let lookup = faucet_claim_marker_path(&adopted_account_id_norito(&new_id), &semantic);
        let value = adopted.get(&lookup).expect("the claim is still consumed");
        assert!(!adopted.contains_key(&old_path), "no row keeps an old path");
        assert_ne!(lookup, old_path);
        let mut cursor = value.as_slice();
        let record: AdoptedRecord =
            norito::codec::Decode::decode(&mut cursor).expect("an adopted record");
        assert!(cursor.is_empty());
        assert_eq!(record.marker_version, FAUCET_CLAIM_MARKER_VERSION_V1);
        assert_eq!(record.authority, new_id.as_bytes().to_vec());
        assert_eq!(AccountIdBytes::parse(&record.authority), Ok(new_id));
        assert_eq!(record.semantic_hash, semantic);
        assert_eq!(record.first_transaction_hash, first_transaction(first));
        assert_eq!(
            adopted_account_id_norito(&new_id),
            norito::codec::Encode::encode(&record.authority),
            "the record's authority field is the key's authority encoding"
        );
    }
    // The input order does not matter.
    let mut reversed = rows;
    reversed.reverse();
    assert_eq!(
        rekey
            .rekey_faucet_claim_markers(reversed)
            .expect("every marker is carried"),
        adopted
    );
}

/// The rows of one claim, pinned. At main 5e19589ef1 a scratch test (not
/// kept: it needs the predecessor `AccountId`) found the predecessor path and
/// value equal to those of a copy of `iroha_core::tx`'s path formula and of
/// `FaucetClaimConsumptionRecordV1`'s fields over the predecessor `AccountId`,
/// whose encoding is its controller's. The adopted rows pin the post-cutover
/// layout: the authority is a byte sequence of the ID's 50 bytes, as the
/// post-cutover `AccountId` encodes.
#[test]
fn faucet_claim_markers_match_the_pinned_rows() {
    let authority = AccountController::single(key(Algorithm::Ed25519, 7));
    let account = authority.account_id().expect("valid faucet controller");
    assert_eq!(
        norito::codec::Encode::encode(&account),
        adopted_account_id_norito(account.id_bytes())
    );
    let (path, value) = predecessor_row(&authority, [0x5a; 32], 0x33);
    assert_eq!(path, PINNED_PREDECESSOR_PATH);
    assert_eq!(hex::encode(&value), PINNED_PREDECESSOR_VALUE);
    let adopted = table_of(&[authority])
        .rekey_faucet_claim_markers([(path, value)])
        .expect("carried");
    let (new_path, new_value) = adopted.into_iter().next().expect("one row");
    assert_eq!(new_path, PINNED_ADOPTED_PATH);
    assert_eq!(hex::encode(new_value), PINNED_ADOPTED_VALUE);
}

const PINNED_PREDECESSOR_PATH: &str = concat!(
    "faucet_claim_consumed_v1/b5d3822aa4a5dc9603b741bb52e5f1457631d33",
    "35dd89281a0b539597d8fa7d3"
);
const PINNED_PREDECESSOR_VALUE: &str = concat!(
    "0801000000000000004f000000004a2100000000000000010001ea014a016c01",
    "6301e2019c0152010a01be01f50150017b0113012e01c501f901950147017601",
    "ae01be01be017b01920142011e01ea01690114014601d2012c205a5a5a5a5a5a",
    "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a203333333333",
    "333333333333333333333333333333333333333333333333333333"
);
const PINNED_ADOPTED_PATH: &str = concat!(
    "faucet_claim_consumed_v1/bf281f7d4f89eec885dd7557be0067de5e5d707",
    "8f97604d1fa085ce030db2ea5"
);
const PINNED_ADOPTED_VALUE: &str = concat!(
    "0801000000000000003a32000000000000000401468d496f082bf6e36b411162",
    "f07d6f32d0c4f9967d5821e96701b9916bc200815b574efd2d68e6a529985dfc",
    "ceec73c1205a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a",
    "5a5a5a5a5a203333333333333333333333333333333333333333333333333333",
    "333333333333"
);

/// Every malformed row is refused with its path, and then nothing is carried.
#[test]
fn faucet_marker_refusals_name_their_rows() {
    let authority = AccountController::single(key(Algorithm::Ed25519, 8));
    let (good_path, good_value) = predecessor_row(&authority, [1; 32], 1);
    let suffix = good_path
        .strip_prefix(FAUCET_CLAIM_CONSUMED_STATE_PREFIX_V1)
        .expect("prefixed");
    let mut truncated = good_value.clone();
    truncated.pop();
    let mut extended = good_value.clone();
    extended.push(0);
    let (version_path, _) = predecessor_row(&authority, [2; 32], 1);
    let (mismatch_path, _) = predecessor_row(&authority, [3; 32], 1);
    let rows = vec![
        (good_path.clone(), good_value.clone()),
        (
            format!(
                "{FAUCET_CLAIM_CONSUMED_STATE_PREFIX_V1}{}",
                suffix.to_uppercase()
            ),
            good_value.clone(),
        ),
        (
            format!("faucet_claim_consumed_v2/{suffix}"),
            good_value.clone(),
        ),
        (
            good_path[..good_path.len() - 2].to_owned(),
            good_value.clone(),
        ),
        (
            format!("{FAUCET_CLAIM_CONSUMED_STATE_PREFIX_V1}{}", "0".repeat(64)),
            truncated,
        ),
        (
            format!("{FAUCET_CLAIM_CONSUMED_STATE_PREFIX_V1}{}", "1".repeat(64)),
            extended,
        ),
        (
            version_path.clone(),
            predecessor_value(2, &authority, [2; 32], 1),
        ),
        (
            mismatch_path.clone(),
            predecessor_value(1, &authority, [4; 32], 1),
        ),
        (good_path.clone(), good_value),
    ];
    let table = table_of(std::slice::from_ref(&authority));
    let refusals = table
        .rekey_faucet_claim_markers(rows.clone())
        .expect_err("refused");
    assert_eq!(refusals.len(), 8, "{refusals:?}");
    // Review finding 6: the refusals are listed by path, whatever the input
    // order.
    let text = |refusals: &[FaucetMarkerRefusal]| -> Vec<String> {
        refusals.iter().map(ToString::to_string).collect()
    };
    let paths: Vec<&str> = refusals.iter().map(FaucetMarkerRefusal::path).collect();
    let mut sorted = paths.clone();
    sorted.sort_unstable();
    assert_eq!(paths, sorted);
    let mut reversed = rows;
    reversed.reverse();
    assert_eq!(
        text(
            &table
                .rekey_faucet_claim_markers(reversed)
                .expect_err("refused")
        ),
        text(&refusals)
    );
    let malformed = refusals
        .iter()
        .filter(|refusal| matches!(refusal, FaucetMarkerRefusal::MalformedPath { .. }))
        .count();
    assert_eq!(malformed, 3);
    let undecodable = refusals
        .iter()
        .filter(|refusal| matches!(refusal, FaucetMarkerRefusal::UndecodableRecord { .. }))
        .count();
    assert_eq!(undecodable, 2);
    assert!(refusals.iter().any(|refusal| matches!(
        refusal,
        FaucetMarkerRefusal::UnsupportedVersion { path, version: 2 } if *path == version_path
    )));
    let expected = predecessor_row(&authority, [4; 32], 1).0;
    assert!(refusals.iter().any(|refusal| matches!(
        refusal,
        FaucetMarkerRefusal::PathMismatch { path, derived }
            if *path == mismatch_path && *derived == expected
    )));
    assert!(refusals.iter().any(|refusal| matches!(
        refusal,
        FaucetMarkerRefusal::DuplicatePath { path } if *path == good_path
    )));
    for refusal in &refusals {
        assert!(!refusal.to_string().is_empty());
    }
}

/// Review finding 6: a marker whose authority the account table lacks refuses
/// the import; it is never re-keyed by `R` alone.
#[test]
fn an_authority_outside_the_account_table_refuses() {
    let known = AccountController::single(key(Algorithm::Ed25519, 9));
    let unknown = AccountController::single(key(Algorithm::Ed25519, 10));
    let table = table_of(std::slice::from_ref(&known));
    let row = predecessor_row(&unknown, [9; 32], 1);
    let refusals = table
        .rekey_faucet_claim_markers([predecessor_row(&known, [9; 32], 1), row.clone()])
        .expect_err("refused");
    let retired = predecessor_id_bytes(&unknown).expect("a retired ID");
    assert!(
        matches!(
            refusals.as_slice(),
            [FaucetMarkerRefusal::AuthorityNotInAccountTable { path, retired: named }]
                if *path == row.0 && *named == retired
        ),
        "{refusals:?}"
    );
}

/// Review finding 6: faucet rows of two derived authorities that collide,
/// with different semantic hashes, each re-derived to its own path through `R`
/// alone. Through the account table they refuse: the table with both is
/// refused, and one without the second refuses its marker.
#[test]
fn colliding_derived_authorities_refuse_the_markers() {
    let (rekey, first, second) = crate::tests::colliding_derived_rows();
    assert!(
        rekey
            .account_table([first.clone(), second.clone()], 0x02F1)
            .is_err()
    );
    let table = rekey
        .account_table([first.clone()], 0x02F1)
        .expect("a table");
    let authority = |retired: &[u8]| predecessor_controller(retired).expect("a controller");
    let rows = [
        predecessor_row(&authority(&first), [1; 32], 1),
        predecessor_row(&authority(&second), [2; 32], 1),
    ];
    let refusals = table.rekey_faucet_claim_markers(rows).expect_err("refused");
    assert!(
        matches!(
            refusals.as_slice(),
            [FaucetMarkerRefusal::AuthorityNotInAccountTable { retired, .. }] if *retired == second
        ),
        "{refusals:?}"
    );
}

/// Two rows that land on one path refuse the import; neither overwrites the
/// other.
#[test]
fn two_rows_that_re_derive_to_one_path_refuse_the_import() {
    let landing = format!("{FAUCET_CLAIM_CONSUMED_STATE_PREFIX_V1}{}", "a".repeat(64));
    let refusals = collect_adopted([
        ("old-1".to_owned(), Ok((landing.clone(), vec![1]))),
        ("old-2".to_owned(), Ok((landing.clone(), vec![2]))),
    ])
    .expect_err("a collision refuses");
    assert_eq!(refusals.len(), 1);
    assert!(matches!(
        &refusals[0],
        FaucetMarkerRefusal::Collision { path, first, second }
            if *path == landing && first == "old-1" && second == "old-2"
    ));
    let other = format!("{FAUCET_CLAIM_CONSUMED_STATE_PREFIX_V1}{}", "b".repeat(64));
    let rows = collect_adopted([
        ("old-2".to_owned(), Ok((other.clone(), vec![2]))),
        ("old-1".to_owned(), Ok((landing.clone(), vec![1]))),
    ])
    .expect("distinct paths");
    assert_eq!(
        rows.into_iter().collect::<Vec<_>>(),
        vec![(landing, vec![1]), (other, vec![2])]
    );
}
