//! Format rules of shreds, block trees, markers and transactions.

use super::*;
use crate::test_support::ethereum::plain_hex;
use crate::test_support::solana::{
    batch, footer, nonce_transaction, parent_marker, shreds as raw_shreds, version_1_transaction,
};

fn data_shred() -> Vec<u8> {
    raw_shreds(77, 76, 9_065, &[vec![1, 2, 3], vec![4; 2_000]])[33][64..64 + SIGNED_BYTES].to_vec()
}

#[test]
fn a_data_shred_opens_with_its_fields() {
    let signed = data_shred();
    let shred = DataShred::parse(&signed).expect("data shred");
    assert_eq!(
        (shred.slot, shred.index, shred.shred_version),
        (77, 33, 9_065)
    );
    assert_eq!((shred.set(), shred.completes), (1, false));
    assert_eq!(shred.data, [4; 963]);
    let mut last = signed.clone();
    last[21] = 0xc0;
    assert!(DataShred::parse(&last).expect("last shred").completes);
    let mut resigned = signed;
    resigned[0] = VARIANT_RESIGNED;
    assert_eq!(DataShred::parse(&resigned), None, "wrong length");
    resigned.truncate(RESIGNED_BYTES);
    assert_eq!(DataShred::parse(&resigned), None, "data reaches the root");
    resigned[22..24].copy_from_slice(&987_u16.to_le_bytes());
    assert_eq!(
        DataShred::parse(&resigned).expect("resigned").data.len(),
        899
    );
}

#[test]
fn unknown_or_inconsistent_shreds_are_refused() {
    let signed = data_shred();
    for variant in [0x86, 0x95, 0x97, 0x66, 0x76, 0xa5, 0x00, 0xff] {
        let mut bad = signed.clone();
        bad[0] = variant;
        assert_eq!(DataShred::parse(&bad), None, "variant {variant:#x}");
    }
    for (at, value) in [
        (9, 64_u32.to_le_bytes().to_vec()),
        (9, 31_u32.to_le_bytes().to_vec()),
        (15, 33_u32.to_le_bytes().to_vec()),
        (22, 87_u16.to_le_bytes().to_vec()),
        (22, 1_052_u16.to_le_bytes().to_vec()),
    ] {
        let mut bad = signed.clone();
        bad[at..at + value.len()].copy_from_slice(&value);
        assert_eq!(DataShred::parse(&bad), None, "{value:?} at {at}");
    }
    assert_eq!(DataShred::parse(&signed[..SIGNED_BYTES - 1]), None);
    assert_eq!(DataShred::parse(&[]), None);
}

#[test]
fn both_ways_to_a_set_root_agree() {
    let raw = raw_shreds(77, 76, 1, &[vec![9; 5_000]]);
    let leaves: Vec<_> = raw
        .iter()
        .map(|raw| shred_leaf(&raw[64..64 + SIGNED_BYTES]))
        .collect();
    let proof = |at: usize| &raw[at][64 + SIGNED_BYTES..];
    let root = set_root(leaves[0], 0, proof(0)).expect("root");
    for (at, leaf) in leaves.iter().enumerate() {
        let index = u32::try_from(at).unwrap();
        assert_eq!(set_root(*leaf, index, proof(at)), Some(root));
        assert_eq!(set_root(*leaf, index + 64, proof(at)), Some(root));
        assert_ne!(set_root(*leaf, index ^ 1, proof(at)), Some(root));
        assert_eq!(set_root(*leaf, index, &proof(at)[..100]), None);
    }
    let leaves = <[[u8; 32]; 32]>::try_from(leaves).unwrap();
    assert_eq!(set_root_of(leaves, &proof(0)[100..]), Some(root));
    assert_eq!(set_root_of(leaves, &proof(0)[80..]), None);
}

#[test]
fn a_block_id_opens_only_at_the_depth_of_its_tree() {
    assert_eq!(
        [1, 2, 3, 4, 5, 8, 9, 1_024, 1_025].map(tree_depth),
        [0, 1, 2, 2, 3, 3, 4, 10, 11]
    );
    let parent = [3; 32];
    let sets = [[10; 32], [11; 32], [12; 32]];
    let last = parent_leaf(40, &parent, 3);
    let left = join(&sets[0], &sets[1]);
    let right = join(&sets[2], &last);
    let id = join(&left, &right);
    let path = [&sets[2][..20], &left[..20]].concat();
    assert!(opens_parent(&id, 40, &parent, 3, &path));
    assert!(!opens_parent(&id, 41, &parent, 3, &path));
    assert!(!opens_parent(&id, 40, &[4; 32], 3, &path));
    assert!(!opens_parent(&id, 40, &parent, 2, &path));
    assert!(!opens_parent(&id, 40, &parent, 3, &path[..20]));
    let path = [&sets[0][..20], &right[..20]].concat();
    assert!(opens_set(&id, 3, 1, sets[1], &path));
    assert!(!opens_set(&id, 3, 0, sets[1], &path));
    assert!(!opens_set(&id, 1, 1, sets[1], &path), "beyond the sets");
    // The node over sets 0 and 1 is not a set, although its hash has the same form.
    assert!(!opens_set(&id, 3, 0, left, &right[..20]));
    assert!(!opens_set(&id, u32::MAX, 0, left, &right[..20]));
}

#[test]
fn markers_open_only_in_their_known_form() {
    let parent = (40, [3; 32]);
    let header = parent_marker(1, parent);
    let replacement = parent_marker(2, parent);
    let footer = footer(1_798_643_852_722, None);
    let read = |component: &[u8]| {
        (
            header_parent(component),
            replacement_parent(component),
            footer_time(component),
        )
    };
    assert_eq!(read(&header), (Some(parent), None, None));
    assert_eq!(read(&replacement), (None, Some(parent), None));
    assert_eq!(read(&footer), (None, None, Some(1_798_643_852_722_000_000)));
    assert_eq!(read(&batch(&[vec![]])), (None, None, None));
    // Entry count, marker version, body length and body version.
    for (at, value) in [(0, 1), (8, 2), (11, 40), (13, 2)] {
        let mut bad = header.clone();
        bad[at] = value;
        assert_eq!(read(&bad), (None, None, None), "{value} at {at}");
    }
    assert_eq!(header_parent(&header[..header.len() - 1]), None);
}

#[test]
fn a_nonce_transaction_names_its_account_and_value() {
    for versioned in [false, true] {
        let bytes = nonce_transaction(versioned, &[7; 32], &[8; 32]);
        let batch = batch(&[vec![], vec![bytes.clone(), bytes.clone()]]);
        let found: Vec<_> = transactions(&batch).collect();
        assert_eq!(
            found
                .iter()
                .map(|found| (found.entry, found.index, found.end))
                .collect::<Vec<_>>(),
            [(1, 0, batch.len() - bytes.len()), (1, 1, batch.len())]
        );
        let transaction = transaction_at(&batch, 1, 1).expect("transaction");
        assert_eq!(Some(transaction), found[1].transaction);
        assert_eq!(transaction.spent_nonce(), Some((&[7; 32][..], [8; 32])));
        for (entry, index) in [(0, 0), (1, 2), (2, 0)] {
            assert_eq!(transaction_at(&batch, entry, index), None);
        }
    }
}

#[test]
fn other_transactions_spend_no_nonce() {
    let bytes = nonce_transaction(false, &[7; 32], &[8; 32]);
    let header = 65;
    let instruction = bytes.len() - 10;
    let spends = |bytes: &[u8]| {
        let batch = batch(&[vec![bytes.to_vec()]]);
        transaction_at(&batch, 0, 0)
            .expect("a known format")
            .spent_nonce()
            .is_some()
    };
    assert!(spends(&bytes));
    for (at, value, why) in [
        (header + 2, 3, "the account is read-only"),
        (instruction, 2, "another program"),
        (instruction, 9, "a program outside the static keys"),
        (instruction + 2, 9, "an account outside the static keys"),
        (instruction + 6, 5, "another instruction"),
    ] {
        let mut other = bytes.clone();
        other[at] = value;
        assert!(!spends(&other), "{why}");
    }
    // Longer instruction data, and no instruction at all.
    let mut longer = bytes.clone();
    longer[instruction + 5] = 5;
    longer.push(0);
    assert!(!spends(&longer));
    let mut none = bytes[..instruction].to_vec();
    none[instruction - 1] = 0;
    assert!(!spends(&none));
}

#[test]
fn unknown_transaction_formats_end_the_batch() {
    let good = nonce_transaction(false, &[7; 32], &[8; 32]);
    let versioned = nonce_transaction(true, &[7; 32], &[8; 32]);
    let refused = |bytes: Vec<u8>, why: &str| {
        let batch = batch(&[vec![bytes, good.clone()]]);
        assert_eq!(transactions(&batch).count(), 0, "{why}");
        assert_eq!(transaction_at(&batch, 0, 1), None, "{why}");
    };
    for (source, at, value, why) in [
        (&good, 0, 0, "no signature"),
        (&good, 0, 13, "too many signatures"),
        (&good, 0, 0x81, "version 1 with the content of another"),
        (&good, 0, 0x82, "version 2"),
        (&versioned, 65, 0x81, "message version 1"),
        (&good, 65, 2, "more signers than signatures"),
        (&good, 66, 1, "no writable signer"),
        (&good, 67, 4, "more read-only keys than keys"),
    ] {
        let mut bad = source.clone();
        bad[at] = value;
        refused(bad, why);
    }
    // A key count of 4 in two bytes instead of one.
    let mut alias = good.clone();
    alias.splice(68..69, [0x84, 0x00]);
    refused(alias, "a longer form of a short length");
    let mut batch = batch(&[vec![good.clone()]]);
    batch.extend_from_slice(&good);
    assert_eq!(transactions(&batch).count(), 1, "bytes after the entries");
    batch.truncate(60);
    assert_eq!(transactions(&batch).count(), 0);
}

#[test]
fn a_transaction_of_version_1_is_passed_over() {
    let old = nonce_transaction(false, &[7; 32], &[8; 32]);
    let new = version_1_transaction(&[7; 32], &[8; 32]);
    let block = batch(&[
        vec![new.clone(), old.clone(), new.clone()],
        vec![old.clone()],
    ]);
    let found: Vec<_> = transactions(&block).collect();
    let places = [(0, 0), (0, 1), (0, 2), (1, 0)];
    assert_eq!(
        found
            .iter()
            .map(|found| (found.entry, found.index))
            .collect::<Vec<_>>(),
        places
    );
    assert_eq!(found[0].transaction, None);
    assert_eq!(found[1].end - found[0].end, old.len());
    assert_eq!(found[2].transaction, None);
    assert_eq!(found[2].end - found[1].end, new.len());
    assert_eq!(found[3].end, block.len());
    for ((entry, index), known) in places.into_iter().zip([false, true, false, true]) {
        let transaction = transaction_at(&block, entry, index);
        assert_eq!(transaction.is_some(), known);
        if let Some(transaction) = transaction {
            assert_eq!(transaction.spent_nonce(), Some((&[7; 32][..], [8; 32])));
        }
    }
    // Every length counts, so a wrong one ends the reading.
    for (at, value, why) in [
        (1, 13, "too many signatures"),
        (4, 0b101, "half a priority fee"),
        (4, 0b10_0111, "an unknown setting"),
        (4, 0b011, "a compute limit less"),
        (40, 2, "an instruction more"),
        (41, 5, "an address more"),
    ] {
        let mut bad = new.clone();
        assert_ne!(bad[at], value, "{why}");
        bad[at] = value;
        let batch = batch(&[vec![bad, old.clone()]]);
        assert_eq!(transaction_at(&batch, 0, 1), None, "{why}");
    }
    for end in 0..new.len() {
        assert_eq!(
            transactions(&batch(&[vec![new[..end].to_vec()]])).count(),
            0
        );
    }
}

#[test]
fn compact_lengths_have_one_form() {
    let read = |bytes: &[u8]| Reader::new(bytes).compact();
    assert_eq!(read(&[0]), Some(0));
    assert_eq!(read(&[0x7f]), Some(127));
    assert_eq!(read(&[0x80, 0x01]), Some(128));
    assert_eq!(read(&[0xff, 0x7f]), Some(16_383));
    for bad in [&[][..], &[0x80], &[0x80, 0x00], &[0x80, 0x80, 0x01]] {
        assert_eq!(read(bad), None, "{bad:?}");
    }
}

#[test]
fn hashes_match_solanas_own() {
    assert_eq!(nonce_of(&[0; 32]), sha256(&[b"DURABLE_NONCE", &[0; 32]]));
    // `PublicKey.findProgramAddressSync` of @solana/web3.js.
    for (seed, bump, address) in [
        (
            0,
            255,
            "8e064932d0397863a45d717394af48678d13ef9f9cf5e6ff045dcff4b0004829",
        ),
        (
            1,
            254,
            "8d7d740395e45c05b7c74e71b27b7bf5f4cfe81863749d0864b2bf5d29cfa710",
        ),
        (
            2,
            253,
            "f2a517d64f0a33eda706c5d7611b32183520770df5489eb5e65be83071871803",
        ),
        (
            3,
            255,
            "68a2da0f299093cfe19c51baf2fbb7f2ceed9a27eded26a86452d2baf7dae69c",
        ),
    ] {
        let (found, at) = find_program_address(&[b"seed", &[seed]], &[0x91; 32]).expect("address");
        assert_eq!((plain_hex(address), bump), (found.to_vec(), at));
        assert_eq!(
            program_address(&[b"seed", &[seed]], bump, &[0x91; 32]),
            found
        );
    }
}
