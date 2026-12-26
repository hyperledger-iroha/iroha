//! Isolated experiments in recursive hash-based offline value proofs.
#![forbid(unsafe_code)]

use plonky2::{field::goldilocks_field::GoldilocksField, plonk::circuit_builder::CircuitBuilder};

type F = GoldilocksField;
type B = CircuitBuilder<F, 2>;

mod approvals;
mod auth;
mod authorization;
mod codec;
pub mod grant;
mod history;
pub mod journal;
mod money;
mod multiproof;
mod recursive;
mod relation;
mod suite;
mod wallet;
mod wire;
pub use auth::Key;
pub use wallet::{Identity, Settlement, Wallet, verify_transfer};

pub use recursive::{Engine, MAX_SETUP, Verifier};

fn digest_bytes(value: relation::Digest) -> [u8; 32] {
    use plonky2::field::types::PrimeField64;
    let mut out = [0; 32];
    for (chunk, word) in out.as_chunks_mut::<8>().0.iter_mut().zip(value.elements) {
        chunk.copy_from_slice(&word.to_canonical_u64().to_le_bytes());
    }
    out
}
