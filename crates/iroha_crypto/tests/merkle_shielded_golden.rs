//! Golden vectors for shielded commitment Merkle roots and proofs.
//!
//! Run `scripts/ci_check_shielded_merkle.sh` to check these vectors together
//! with the independent leaf and empty-tree digests.

use std::num::NonZeroU64;

use iroha_crypto::{MerkleProof, MerkleTree, MerkleTreeCommitment};

const HEX_EMPTY_D0: &str = "00E7E4B201291FCABF1EE078A09F8EC3A5D73608971F64F352E10045B3041695";
const HEX_EMPTY_D1: &str = "C135A96E299AD0BC4CD5A1818696E603DBA410993C194154274BA827EDDD8193";
const HEX_EMPTY_D4: &str = "428A69DC240C901D8F4F736ABA5B298F8597F60C4C5BF01BD495615D0E2249C7";
const HEX_ROOT_1: &str = "00E7E4B201291FCABF1EE078A09F8EC3A5D73608971F64F352E10045B3041695";
const HEX_ROOT_2: &str = "C56A47B4A1D93964261C53FFDC753CA804E26404BBBA835614AEB513221CE543";
const HEX_ROOT_5: &str = "C4F8B14528E8277E17E59720C1F3DDBF2F5CBA686040FB5A876ED2F2B6A0A79D";
// 2-leaf proofs (siblings bottom→top)
const HEX_PROOF_2_IDX0: &[&str] =
    &["37EB3F01F72BA4DE7381793FE711EE68FDC334A9BDCC963D048F9B963A929701"];
const HEX_PROOF_2_IDX1: &[&str] =
    &["00E7E4B201291FCABF1EE078A09F8EC3A5D73608971F64F352E10045B3041695"];
// 5-leaf proof for idx=3 (siblings bottom→top)
const HEX_PROOF_5_IDX3: &[&str] = &[
    "F04069B786E254DB31BC57B6E17B0FC151BE4B6109B8990DB2C70B586AC549A5",
    "C56A47B4A1D93964261C53FFDC753CA804E26404BBBA835614AEB513221CE543",
    "077ED50C7F0C75B50F8199802C66D3F6947E73582BD6E618E546F809F4269B1F",
];

fn assert_audit_path(proof: &MerkleProof<[u8; 32]>, expected: &[&str]) {
    assert_eq!(proof.audit_path().len(), expected.len());
    for (sibling, &hex) in proof.audit_path().iter().zip(expected) {
        let hash = sibling.as_ref().expect("expected a sibling at this level");
        assert_eq!(hex::encode_upper(hash.as_ref()), hex);
    }
}

#[test]
fn golden_empty_roots_match_constants() {
    let r0 = MerkleTree::<[u8; 32]>::shielded_empty_root(0);
    let r1 = MerkleTree::<[u8; 32]>::shielded_empty_root(1);
    let r4 = MerkleTree::<[u8; 32]>::shielded_empty_root(4);
    assert_eq!(HEX_EMPTY_D0, hex::encode_upper(r0));
    assert_eq!(HEX_EMPTY_D1, hex::encode_upper(r1));
    assert_eq!(HEX_EMPTY_D4, hex::encode_upper(r4));
}

#[test]
fn golden_small_trees_and_membership_proofs() {
    // 1‑leaf tree (leaf = domain‑tagged zero)
    let l0 = MerkleTree::<[u8; 32]>::shielded_leaf_from_commitment([0u8; 32]);
    let t1: MerkleTree<[u8; 32]> = [l0].into_iter().collect();
    let r1 = t1.root().expect("root");
    assert_eq!(HEX_ROOT_1, hex::encode_upper(r1.as_ref()));
    let p1 = t1.get_proof(0).expect("proof");
    assert!(p1.verify(&l0, &t1.commitment().expect("commitment")));
    // 2‑leaf tree (leaf0, leaf1 = domain‑tagged ones)
    let l1 = MerkleTree::<[u8; 32]>::shielded_leaf_from_commitment([1u8; 32]);
    let t2: MerkleTree<[u8; 32]> = [l0, l1].into_iter().collect();
    let r2 = t2.root().expect("root");
    assert_eq!(HEX_ROOT_2, hex::encode_upper(r2.as_ref()));
    let p2_l = t2.get_proof(0).expect("proof");
    let p2_r = t2.get_proof(1).expect("proof");
    let c2 = t2.commitment().expect("commitment");
    assert!(p2_l.verify(&l0, &c2));
    assert!(p2_r.verify(&l1, &c2));
    let wrong_count_commitment = MerkleTreeCommitment::new(
        *c2.root(),
        NonZeroU64::new(4).expect("wrong test count remains non-zero"),
    );
    assert!(!p2_l.verify(&l0, &wrong_count_commitment));
    assert!(!p2_r.verify(&l1, &wrong_count_commitment));
    assert_audit_path(&p2_l, HEX_PROOF_2_IDX0);
    assert_audit_path(&p2_r, HEX_PROOF_2_IDX1);
    // 5‑leaf tree (deeper) — use different commitments
    let l2 = MerkleTree::<[u8; 32]>::shielded_leaf_from_commitment([2u8; 32]);
    let l3 = MerkleTree::<[u8; 32]>::shielded_leaf_from_commitment([3u8; 32]);
    let l4 = MerkleTree::<[u8; 32]>::shielded_leaf_from_commitment([4u8; 32]);
    let t5: MerkleTree<[u8; 32]> = [l0, l1, l2, l3, l4].into_iter().collect();
    let r5 = t5.root().expect("root");
    assert_eq!(HEX_ROOT_5, hex::encode_upper(r5.as_ref()));
    // Prove index 3
    let p3 = t5.get_proof(3).expect("proof");
    assert!(p3.verify(&l3, &t5.commitment().expect("commitment")));
    assert_audit_path(&p3, HEX_PROOF_5_IDX3);
}
