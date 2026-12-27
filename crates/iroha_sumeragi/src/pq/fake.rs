//! Deterministic fake ML-DSA half for tests and the simulator.
//!
//! Like [`crate::testing::FakeCrypto`], the fake scheme is computable from public data: a
//! signature is a SHA-256 expansion of the key and the message, so it verifies by recomputation.
//! It models the hybrid suite's layouts and checks (exact lengths, one key per seat, position
//! binding), not unforgeability; the simulator's oracles check provenance separately.

use super::{
    PQ_SIGNATURE_LEN, PqCrypto, PqPublicKey, PqRoster, PqRosterError, PqSignature, PqSigner,
};
use crate::{
    crypto::SigningError,
    preimage,
    testing::sha256,
    types::{Committee, PublicKey},
};

const TAG_FAKE_PQ_PK: &[u8] = b"sumeragi/fake-pq-pk";
const TAG_FAKE_PQ_SIG: &[u8] = b"sumeragi/fake-pq-sig";

/// The fake ML-DSA key of the member whose consensus key is `member`:
/// `SHA-256("sumeragi/fake-pq-pk" ‖ kb(member))` (32 bytes).
pub fn fake_pq_key(member: &PublicKey) -> PqPublicKey {
    let mut input = TAG_FAKE_PQ_PK.to_vec();
    preimage::put_kb(&mut input, member);
    PqPublicKey::new(sha256(&input).to_vec()).expect("a 32-byte key is well formed")
}

/// The fake signature of `key` over `msg`: with `seed = SHA-256("sumeragi/fake-pq-sig" ‖
/// be16(len(key)) ‖ key ‖ msg)`, block `i` of the [`PQ_SIGNATURE_LEN`] bytes is
/// `SHA-256(seed ‖ be16(i))` (the last block truncated).
pub fn fake_pq_sig(key: &PqPublicKey, msg: &[u8]) -> PqSignature {
    let mut input = TAG_FAKE_PQ_SIG.to_vec();
    let key_len = u16::try_from(key.as_bytes().len()).unwrap_or(u16::MAX);
    input.extend_from_slice(&key_len.to_be_bytes());
    input.extend_from_slice(key.as_bytes());
    input.extend_from_slice(msg);
    let seed = sha256(&input);
    let mut out = [0u8; PQ_SIGNATURE_LEN];
    let mut block_input = [0u8; 34];
    block_input[..32].copy_from_slice(&seed);
    for (block, chunk) in out.chunks_mut(32).enumerate() {
        let index = u16::try_from(block).unwrap_or(u16::MAX);
        block_input[32..].copy_from_slice(&index.to_be_bytes());
        let digest = sha256(&block_input);
        chunk.copy_from_slice(&digest[..chunk.len()]);
    }
    PqSignature(out)
}

/// The fake verifier: recompute and compare.
#[derive(Clone, Copy, Debug, Default)]
pub struct FakePqCrypto;

impl PqCrypto for FakePqCrypto {
    fn verify_pq(&self, key: &PqPublicKey, msg: &[u8], sig: &PqSignature) -> bool {
        key.is_well_formed() && fake_pq_sig(key, msg) == *sig
    }
}

/// A deterministic fake ML-DSA signing key.
#[derive(Clone, Debug)]
pub struct FakePqSigner {
    key: PqPublicKey,
}

impl FakePqSigner {
    /// The ML-DSA signer of the member whose consensus key is `member` ([`fake_pq_key`]).
    pub fn for_member(member: &PublicKey) -> Self {
        Self {
            key: fake_pq_key(member),
        }
    }
}

impl PqSigner for FakePqSigner {
    fn pq_public_key(&self) -> &PqPublicKey {
        &self.key
    }

    fn pq_sign(&self, preimage: &[u8]) -> Result<PqSignature, SigningError> {
        Ok(fake_pq_sig(&self.key, preimage))
    }
}

/// The fake roster of `committee`: [`fake_pq_key`] of every member, in seat order.
///
/// # Errors
/// [`PqRoster::new`]'s refusals (in particular a committee above the hybrid bound).
pub fn fake_roster(committee: &Committee) -> Result<PqRoster, PqRosterError> {
    PqRoster::new(
        committee,
        committee.members().iter().map(fake_pq_key).collect(),
    )
}
