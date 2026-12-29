#![cfg(feature = "ivm_zk_tests")]
use ivm::{
    halo2::{ECPoint, MintCircuit, MintPublic, MintWitness},
    pedersen_commit_truncated,
};

use crate::poseidon_test_common::poseidon_hash6 as poseidon_hash;

fn expected_public(w: &MintWitness) -> MintPublic {
    let coin_commitment = poseidon_hash(&[
        w.recipient.x,
        w.recipient.y,
        w.value,
        w.token_id,
        w.serial,
        w.hook_id,
        w.hook_data,
    ]);
    let value_commitment = ECPoint {
        x: pedersen_commit_truncated(w.value, w.value_blind),
        y: 0,
    };
    let token_commitment = poseidon_hash(&[w.token_id, w.token_blind]);
    MintPublic {
        coin_commitment,
        value_commitment,
        token_commitment,
    }
}

fn mint_witness(
    recipient: (u64, u64),
    value: u64,
    token_id: u64,
    serial: u64,
    value_blind: u64,
    token_blind: u64,
) -> MintWitness {
    MintWitness {
        recipient: ECPoint {
            x: recipient.0,
            y: recipient.1,
        },
        value,
        token_id,
        serial,
        hook_id: 0,
        hook_data: 0,
        value_blind,
        token_blind,
    }
}

#[test]
fn test_mint_circuit_verify_ok() {
    let witness = mint_witness((10, 20), 5, 7, 11, 3, 13);
    let public = expected_public(&witness);
    assert!(MintCircuit::new(witness, public).verify().is_ok());
}

#[test]
fn test_mint_circuit_bad_commitment() {
    let witness = mint_witness((1, 2), 3, 4, 5, 6, 7);
    let public = MintPublic {
        coin_commitment: 123, // incorrect
        value_commitment: ECPoint { x: 0, y: 0 },
        token_commitment: 0,
    };
    let circuit = MintCircuit::new(witness, public);
    assert!(circuit.verify().is_err());
}

#[test]
fn test_mint_circuit_bad_value_commitment() {
    let witness = mint_witness((8, 9), 4, 6, 10, 2, 5);
    let mut public = expected_public(&witness);
    public.value_commitment.x = public.value_commitment.x.wrapping_add(1);
    let circuit = MintCircuit::new(witness, public);
    assert!(circuit.verify().is_err());
}

#[test]
fn test_mint_circuit_bad_token_commitment() {
    let witness = mint_witness((3, 4), 9, 2, 14, 1, 7);
    let mut public = expected_public(&witness);
    public.token_commitment = public.token_commitment.wrapping_add(1);
    let circuit = MintCircuit::new(witness, public);
    assert!(circuit.verify().is_err());
}
