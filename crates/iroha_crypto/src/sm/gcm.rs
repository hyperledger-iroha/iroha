//! Detached SM4-GCM for the 96-bit nonce and 128-bit tag in RFC 8998 §3.5.1.

use ctr::{CtrCore, flavors::Ctr32BE};
use ghash::{Block, GHash, universal_hash::UniversalHash};
use sm4::{
    Sm4,
    cipher::{BlockCipherEncrypt, InnerIvInit, KeyInit, StreamCipherCore},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroize;

use crate::Error;

// SP 800-38D §5.2.1.1 permits 2^39 - 256 plaintext bits. J0 ends in 1,
// leaving counters 2 through 2^32 - 1 for the payload.
const MAX_PAYLOAD: u64 = (u32::MAX as u64 - 1) * 16;

pub(super) fn validate_lengths(aad: u64, payload: u64) -> Result<(), Error> {
    if payload > MAX_PAYLOAD || aad > u64::MAX / 8 {
        return Err(Error::Other(
            "SM4-GCM input exceeds supported length".into(),
        ));
    }
    Ok(())
}

/// GHASH uses H = E(K, 0). The first counter block masks the tag, and
/// consuming it leaves the counter at inc32(J0) for the message.
fn initialize(key: &[u8; 16], nonce: &[u8; 12]) -> (GHash, Block, CtrCore<Sm4, Ctr32BE>) {
    let cipher = Sm4::new(key.into());
    let mut h = Block::default();
    cipher.encrypt_block(&mut h);
    let ghash = GHash::new(&h);
    h.zeroize();

    let mut j0 = Block::default();
    j0[..12].copy_from_slice(nonce);
    j0[15] = 1;
    let mut counter = CtrCore::inner_iv_init(cipher, &j0);
    let mut mask = Block::default();
    counter.write_keystream_block(&mut mask);
    (ghash, mask, counter)
}

fn tag(mut hash: GHash, mut mask: Block, aad: &[u8], ciphertext: &[u8]) -> [u8; 16] {
    // AAD and ciphertext are independently zero-padded. Their unpadded bit
    // lengths form the last block, in network order (SP 800-38D §7.1).
    hash.update_padded(aad);
    hash.update_padded(ciphertext);
    let mut lengths = Block::default();
    lengths[..8].copy_from_slice(&((aad.len() as u64) * 8).to_be_bytes());
    lengths[8..].copy_from_slice(&((ciphertext.len() as u64) * 8).to_be_bytes());
    hash.update(&[lengths]);
    for (byte, hash_byte) in mask.iter_mut().zip(hash.finalize()) {
        *byte ^= hash_byte;
    }
    mask.into()
}

pub(super) fn encrypt(
    key: &[u8; 16],
    nonce: &[u8; 12],
    aad: &[u8],
    plaintext: &[u8],
) -> (Vec<u8>, [u8; 16]) {
    let (hash, mask, counter) = initialize(key, nonce);
    let mut ciphertext = plaintext.to_vec();
    counter.apply_keystream_partial(ciphertext.as_mut_slice().into());
    let tag = tag(hash, mask, aad, &ciphertext);
    (ciphertext, tag)
}

pub(super) fn decrypt(
    key: &[u8; 16],
    nonce: &[u8; 12],
    aad: &[u8],
    ciphertext: &[u8],
    supplied_tag: &[u8; 16],
) -> Result<Vec<u8>, Error> {
    let (hash, mask, counter) = initialize(key, nonce);
    if !bool::from(tag(hash, mask, aad, ciphertext).ct_eq(supplied_tag)) {
        return Err(Error::Other("SM4-GCM decryption failed".into()));
    }
    let mut plaintext = ciphertext.to_vec();
    counter.apply_keystream_partial(plaintext.as_mut_slice().into());
    Ok(plaintext)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_counter_and_bit_length_boundaries() {
        assert!(validate_lengths(u64::MAX / 8, (1_u64 << 36) - 32).is_ok());
        assert!(validate_lengths(0, (1_u64 << 36) - 31).is_err());
        assert!(validate_lengths(u64::MAX / 8 + 1, 0).is_err());
    }
}
