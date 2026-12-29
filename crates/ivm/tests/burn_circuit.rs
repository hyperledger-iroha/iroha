#![cfg(feature = "ivm_zk_tests")]
use ivm::{
    halo2::{
        BurnCircuit, BurnPublic, BurnWitness, ECPoint, compute_nullifier, derive_public_key,
        verify_merkle_path,
    },
    pedersen_commit_truncated,
};

use crate::poseidon_test_common::poseidon_hash6 as poseidon_hash;

fn expected_public(w: &BurnWitness) -> BurnPublic {
    let nullifier = compute_nullifier(w.secret_key, w.serial);
    let value_commitment = ECPoint {
        x: pedersen_commit_truncated(w.value, w.value_blind),
        y: 0,
    };
    let token_commitment = poseidon_hash(&[w.token_id, w.token_blind]);
    let pk = derive_public_key(w.secret_key);
    let coin = poseidon_hash(&[
        pk.x,
        pk.y,
        w.value,
        w.token_id,
        w.serial,
        w.hook_id,
        w.hook_data,
    ]);
    let leaf = if w.value == 0 { 0 } else { coin };
    let merkle_root = verify_merkle_path(leaf, w.leaf_index, &w.merkle_path);
    let hook_commitment = poseidon_hash(&[w.hook_data, w.hook_blind]);
    let sig_public = derive_public_key(w.sig_secret);
    BurnPublic {
        nullifier,
        value_commitment,
        token_commitment,
        merkle_root,
        hook_commitment,
        hook_id: w.hook_id,
        sig_public,
    }
}

fn burn_witness(value: u64, leaf_index: u32) -> BurnWitness {
    BurnWitness {
        secret_key: 9,
        value,
        token_id: 7,
        value_blind: 3,
        token_blind: 13,
        serial: 11,
        hook_id: 0,
        hook_data: 0,
        hook_blind: 21,
        leaf_index,
        merkle_path: [0; 32],
        sig_secret: 4,
    }
}

fn burn_circuit_with_public(mutate: fn(&mut BurnPublic)) -> BurnCircuit {
    let witness = burn_witness(5, 0);
    let mut public = expected_public(&witness);
    mutate(&mut public);
    BurnCircuit::new(witness, public)
}

#[test]
fn test_burn_circuit_verify_ok() {
    assert!(burn_circuit_with_public(|_| {}).verify().is_ok());
}

#[test]
fn test_burn_circuit_bad_nullifier() {
    assert!(
        burn_circuit_with_public(|public| public.nullifier = 123)
            .verify()
            .is_err()
    );
}

#[test]
fn test_burn_circuit_bad_signature_key() {
    assert!(
        burn_circuit_with_public(|public| public.sig_public = ECPoint { x: 999, y: 0 })
            .verify()
            .is_err()
    );
}

#[test]
fn test_burn_circuit_bad_merkle_root() {
    assert!(
        burn_circuit_with_public(|public| {
            public.merkle_root = public.merkle_root.wrapping_add(1);
        })
        .verify()
        .is_err()
    );
}

#[test]
fn test_burn_circuit_bad_value_commitment() {
    assert!(
        burn_circuit_with_public(|public| {
            public.value_commitment.x = public.value_commitment.x.wrapping_add(1);
        })
        .verify()
        .is_err()
    );
}

#[test]
fn test_burn_circuit_bad_token_commitment() {
    assert!(
        burn_circuit_with_public(|public| {
            public.token_commitment = public.token_commitment.wrapping_add(1);
        })
        .verify()
        .is_err()
    );
}

#[test]
fn test_burn_circuit_bad_hook_commitment() {
    assert!(
        burn_circuit_with_public(|public| {
            public.hook_commitment = public.hook_commitment.wrapping_add(1);
        })
        .verify()
        .is_err()
    );
}

#[test]
fn test_burn_circuit_hook_id_mismatch() {
    assert!(
        burn_circuit_with_public(|public| public.hook_id = 1)
            .verify()
            .is_err()
    );
}

#[test]
fn test_burn_circuit_zero_value_dummy() {
    let witness = burn_witness(0, 5);
    let public = expected_public(&witness);
    let circuit = BurnCircuit::new(witness, public);
    assert!(circuit.verify().is_ok());
}

#[test]
fn test_burn_circuit_large_index_parity() {
    // Exercise large leaf_index with a nontrivial path to ensure bit handling
    // remains correct and deterministic.
    let mut path = [0u64; 32];
    for i in 0..32u32 {
        path[i as usize] = (i as u64).wrapping_mul(13).wrapping_add(29);
    }
    let witness = BurnWitness {
        secret_key: 42,
        value: 7,
        token_id: 9,
        value_blind: 5,
        token_blind: 17,
        serial: 3,
        hook_id: 0,
        hook_data: 0,
        hook_blind: 11,
        leaf_index: u32::MAX, // large index; verifier consumes only 32 bits
        merkle_path: path,
        sig_secret: 8,
    };
    let public = expected_public(&witness);
    let circuit = BurnCircuit::new(witness, public);
    assert!(circuit.verify().is_ok());
}
