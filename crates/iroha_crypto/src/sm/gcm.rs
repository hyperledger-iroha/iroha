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

fn apply_keystream(
    counter: CtrCore<Sm4, Ctr32BE>,
    key: &[u8; 16],
    nonce: &[u8; 12],
    buffer: &mut [u8],
) {
    #[cfg(all(feature = "sm-neon", target_arch = "aarch64"))]
    {
        use sm4::cipher::StreamCipherSeekCore;
        let (groups, tail) = buffer.as_chunks_mut::<64>();
        if !groups.is_empty()
            && let Some(tail_offset) = super::sm_accel::xor_gcm_groups(key, nonce, groups)
        {
            // CtrCore starts at J0. The tag mask consumes its first block.
            let mut counter = counter;
            counter.set_block_pos(tail_offset);
            counter.apply_keystream_partial(tail.into());
            return;
        }
    }
    let _ = (key, nonce);
    counter.apply_keystream_partial(buffer.into());
}

pub(super) fn encrypt(
    key: &[u8; 16],
    nonce: &[u8; 12],
    aad: &[u8],
    plaintext: &[u8],
) -> (Vec<u8>, [u8; 16]) {
    let (hash, mask, counter) = initialize(key, nonce);
    let mut ciphertext = plaintext.to_vec();
    apply_keystream(counter, key, nonce, &mut ciphertext);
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
    apply_keystream(counter, key, nonce, &mut plaintext);
    Ok(plaintext)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_counters_and_every_tail_match_the_portable_cipher() {
        let key = core::array::from_fn(|i| (i * 13 + 7) as u8);
        let nonce = core::array::from_fn(|i| (i * 17 + 3) as u8);
        let input: Vec<_> = (0..(65 * 64 + 63)).map(|i| (i * 23) as u8).collect();
        let mut expected = input.clone();
        let (_, _, counter) = initialize(&key, &nonce);
        counter.apply_keystream_partial(expected.as_mut_slice().into());
        for groups in [0, 1, 2, 65] {
            for tail in 0..64 {
                let len = 64 * groups + tail;
                let mut actual = input[..len].to_vec();
                let (_, _, counter) = initialize(&key, &nonce);
                apply_keystream(counter, &key, &nonce, &mut actual);
                assert_eq!(
                    actual,
                    &expected[..len],
                    "{groups} groups, {tail} tail bytes"
                );
            }
        }
    }

    #[test]
    fn last_counter_and_bit_length_boundaries() {
        assert!(validate_lengths(u64::MAX / 8, (1_u64 << 36) - 32).is_ok());
        assert!(validate_lengths(0, (1_u64 << 36) - 31).is_err());
        assert!(validate_lengths(u64::MAX / 8 + 1, 0).is_err());
    }
}
