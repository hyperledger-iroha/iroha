//! SM4-CCM with the variable nonce and tag sizes from SP 800-38C Appendix A.

use sm4::{
    Sm4,
    cipher::{BlockCipherEncrypt, KeyInit},
};
use subtle::ConstantTimeEq;
use zeroize::Zeroize;

use crate::Error;

const BLOCK_SIZE: usize = 16;

/// A0 and B0 share the nonce and L field. B0 also encodes the tag size,
/// presence of AAD and payload size. Keep B0 and derive A0 and tag width from it.
pub(super) struct Headers {
    b0: [u8; BLOCK_SIZE],
}

impl Headers {
    pub(super) fn new(
        nonce: &[u8],
        tag_len: usize,
        has_aad: bool,
        len: usize,
    ) -> Result<Self, Error> {
        if !(4..=16).contains(&tag_len) || !tag_len.is_multiple_of(2) {
            return Err(Error::Other(
                "SM4-CCM tag length must be one of {4,6,8,10,12,14,16} bytes".into(),
            ));
        }
        if !(7..=13).contains(&nonce.len()) {
            return Err(Error::Other(
                "SM4-CCM nonce must be between 7 and 13 bytes".into(),
            ));
        }
        let l = 15 - nonce.len();
        if (len as u128) >= 1_u128 << (8 * l) {
            return Err(Error::Other(
                "SM4-CCM payload length exceeds supported range".into(),
            ));
        }
        let mut b0 = (len as u128).to_be_bytes();
        b0[0] = (u8::from(has_aad) << 6) | (((tag_len as u8 - 2) / 2) << 3) | (l - 1) as u8;
        b0[1..1 + nonce.len()].copy_from_slice(nonce);
        Ok(Self { b0 })
    }

    fn counter0(&self) -> u128 {
        // B0 encodes L-1 in its low three flag bits. A0 has the same nonce,
        // clear authentication flags and an all-zero L-byte counter.
        let mut a0 = self.b0;
        a0[0] &= 7;
        let l = usize::from(a0[0]) + 1;
        a0[BLOCK_SIZE - l..].fill(0);
        u128::from_be_bytes(a0)
    }

    fn tag_len(&self) -> usize {
        2 + 2 * usize::from((self.b0[0] >> 3) & 7)
    }

    fn masked_tag(
        &self,
        counter0: u128,
        cipher: &Sm4,
        aad: &[u8],
        plaintext: &[u8],
    ) -> [u8; BLOCK_SIZE] {
        let mut state = self.b0;
        cipher.encrypt_block((&mut state).into());
        mac_payload(cipher, &mut state, aad, plaintext);
        let mut s0 = counter0.to_be_bytes();
        cipher.encrypt_block((&mut s0).into());
        mask_tag(state, s0)
    }

    #[cfg(all(feature = "sm-neon", target_arch = "aarch64"))]
    fn initial_blocks(
        &self,
        key: &[u8; 16],
        len: usize,
    ) -> Option<zeroize::Zeroizing<[[u8; 16]; 4]>> {
        if len > 2 * BLOCK_SIZE {
            return None;
        }
        super::sm_accel::ccm_initial_blocks(key, &self.b0, &self.counter0().to_be_bytes())
            .map(zeroize::Zeroizing::new)
    }

    #[cfg(all(feature = "sm-neon", target_arch = "aarch64"))]
    fn short_tag(
        key: &[u8; 16],
        blocks: &[[u8; BLOCK_SIZE]; 4],
        aad: &[u8],
        plaintext: &[u8],
    ) -> [u8; BLOCK_SIZE] {
        let mut state = blocks[0];
        if !aad.is_empty() || !plaintext.is_empty() {
            mac_payload(&Sm4::new(key.into()), &mut state, aad, plaintext);
        }
        mask_tag(state, blocks[1])
    }

    pub(super) fn encrypt(
        &self,
        key: &[u8; 16],
        aad: &[u8],
        plaintext: &[u8],
    ) -> (Vec<u8>, Vec<u8>) {
        #[cfg(all(feature = "sm-neon", target_arch = "aarch64"))]
        if let Some(blocks) = self.initial_blocks(key, plaintext.len()) {
            let tag = Self::short_tag(key, &blocks, aad, plaintext);
            let ciphertext = short_payload(&blocks, plaintext);
            return (ciphertext, tag[..self.tag_len()].to_vec());
        }
        let cipher = Sm4::new(key.into());
        let counter0 = self.counter0();
        let tag = self.masked_tag(counter0, &cipher, aad, plaintext);
        let mut ciphertext = plaintext.to_vec();
        apply_keystream(counter0, key, &cipher, &mut ciphertext);
        (ciphertext, tag[..self.tag_len()].to_vec())
    }

    pub(super) fn decrypt(
        &self,
        key: &[u8; 16],
        aad: &[u8],
        ciphertext: &[u8],
        tag: &[u8],
    ) -> Result<Vec<u8>, Error> {
        #[cfg(all(feature = "sm-neon", target_arch = "aarch64"))]
        if let Some(blocks) = self.initial_blocks(key, ciphertext.len()) {
            let plaintext = short_payload(&blocks, ciphertext);
            let expected = Self::short_tag(key, &blocks, aad, &plaintext);
            return self.check_tag(plaintext, &expected, tag);
        }
        let cipher = Sm4::new(key.into());
        let counter0 = self.counter0();
        let mut plaintext = ciphertext.to_vec();
        apply_keystream(counter0, key, &cipher, &mut plaintext);
        let expected = self.masked_tag(counter0, &cipher, aad, &plaintext);
        self.check_tag(plaintext, &expected, tag)
    }

    fn check_tag(
        &self,
        mut plaintext: Vec<u8>,
        expected: &[u8; BLOCK_SIZE],
        tag: &[u8],
    ) -> Result<Vec<u8>, Error> {
        if bool::from(expected[..self.tag_len()].ct_eq(tag)) {
            Ok(plaintext)
        } else {
            plaintext.zeroize();
            Err(Error::Other("SM4-CCM decryption failed".into()))
        }
    }
}

#[cfg(all(feature = "sm-neon", target_arch = "aarch64"))]
fn short_payload(blocks: &[[u8; 16]; 4], input: &[u8]) -> Vec<u8> {
    input
        .iter()
        .zip(blocks[2..].as_flattened())
        .map(|(value, mask)| value ^ mask)
        .collect()
}

fn apply_keystream(counter0: u128, key: &[u8; 16], cipher: &Sm4, buffer: &mut [u8]) {
    // A1 starts the payload. The validated L-byte length bounds the block
    // count, so the portable counter cannot carry into the encoded nonce.
    let first = counter0 + 1;
    #[cfg(all(feature = "sm-neon", target_arch = "aarch64"))]
    {
        let (groups, tail) = buffer.as_chunks_mut::<64>();
        if !groups.is_empty() {
            let start = first.to_be_bytes();
            let prefix = start.first_chunk::<12>().expect("128-bit counter");
            if let Some(blocks) =
                super::sm_accel::xor_ctr32_groups(key, prefix, first as u32, groups)
            {
                xor_counter_portable(cipher, first + u128::from(blocks), tail);
                return;
            }
        }
    }
    let _ = key;
    xor_counter_portable(cipher, first, buffer);
}

fn xor_counter_portable(cipher: &Sm4, first: u128, buffer: &mut [u8]) {
    for (index, chunk) in buffer.chunks_mut(BLOCK_SIZE).enumerate() {
        let mut stream = (first + index as u128).to_be_bytes();
        cipher.encrypt_block((&mut stream).into());
        for (byte, mask) in chunk.iter_mut().zip(stream) {
            *byte ^= mask;
        }
    }
}

fn aad_header(len: u64) -> ([u8; BLOCK_SIZE], usize) {
    let mut first = [0; BLOCK_SIZE];
    let used = if len < 0xff00 {
        first[..2].copy_from_slice(&(len as u16).to_be_bytes());
        2
    } else if let Ok(len) = u32::try_from(len) {
        first[..2].copy_from_slice(&[0xff, 0xfe]);
        first[2..6].copy_from_slice(&len.to_be_bytes());
        6
    } else {
        first[..2].fill(0xff);
        first[2..10].copy_from_slice(&len.to_be_bytes());
        10
    };
    (first, used)
}

fn mask_tag(state: [u8; BLOCK_SIZE], mask: [u8; BLOCK_SIZE]) -> [u8; BLOCK_SIZE] {
    (u128::from_ne_bytes(state) ^ u128::from_ne_bytes(mask)).to_ne_bytes()
}

fn mac_payload(cipher: &Sm4, state: &mut [u8; BLOCK_SIZE], aad: &[u8], plaintext: &[u8]) {
    if !aad.is_empty() {
        let (mut first, prefix_len) = aad_header(aad.len() as u64);
        let head_len = aad.len().min(BLOCK_SIZE - prefix_len);
        first[prefix_len..prefix_len + head_len].copy_from_slice(&aad[..head_len]);
        mac_update(cipher, state, &first);
        mac_update(cipher, state, &aad[head_len..]);
    }
    mac_update(cipher, state, plaintext);
}

// XOR with the zero-padded last block by leaving the rest of the state intact.
fn mac_update(cipher: &Sm4, state: &mut [u8; BLOCK_SIZE], data: &[u8]) {
    let (blocks, tail) = data.as_chunks::<BLOCK_SIZE>();
    for block in blocks {
        *state = (u128::from_ne_bytes(*state) ^ u128::from_ne_bytes(*block)).to_ne_bytes();
        cipher.encrypt_block((&mut *state).into());
    }
    if !tail.is_empty() {
        for (byte, input) in state.iter_mut().zip(tail) {
            *byte ^= input;
        }
        cipher.encrypt_block((&mut *state).into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_header_recovers_counter_and_tag_for_every_width() {
        assert_eq!(core::mem::size_of::<Headers>(), BLOCK_SIZE);
        let nonce: [u8; 13] = core::array::from_fn(|i| 0xd0 + i as u8);
        for n in 7..=13 {
            let l = 15 - n;
            let mut a0 = [0; 16];
            a0[0] = (l - 1) as u8;
            a0[1..1 + n].copy_from_slice(&nonce[..n]);
            for tag_len in (4..=16).step_by(2) {
                for aad in [false, true] {
                    let headers = Headers::new(&nonce[..n], tag_len, aad, 0xfe7c).unwrap();
                    assert_eq!(headers.counter0().to_be_bytes(), a0);
                    assert_eq!(headers.tag_len(), tag_len);
                    assert_eq!(&headers.b0[14..], &[0xfe, 0x7c]);
                }
            }
        }
    }

    #[test]
    fn short_records_match_portable_ccm_and_reject_changed_tags() {
        let key = core::array::from_fn(|i| (i * 19 + 3) as u8);
        let cipher = Sm4::new((&key).into());
        let nonce = [0xa7; 13];
        let input = [0xc9; 33];
        let aad_bytes = [0x3f; 17];
        for nonce_len in 7..=13 {
            for tag_len in (4..=16).step_by(2) {
                for len in [0, 1, 15, 16, 17, 31, 32, 33] {
                    let plaintext = &input[..len];
                    for aad_len in [0, 14, 15, 17] {
                        let aad = &aad_bytes[..aad_len];
                        let headers =
                            Headers::new(&nonce[..nonce_len], tag_len, !aad.is_empty(), len)
                                .unwrap();
                        let a0 = headers.counter0();
                        let expected_tag = headers.masked_tag(a0, &cipher, aad, plaintext);
                        let mut expected = plaintext.to_vec();
                        xor_counter_portable(&cipher, a0 + 1, &mut expected);
                        let (ciphertext, mut tag) = headers.encrypt(&key, aad, plaintext);
                        assert_eq!(ciphertext, expected);
                        assert_eq!(tag, expected_tag[..tag_len]);
                        assert_eq!(
                            headers.decrypt(&key, aad, &ciphertext, &tag).unwrap(),
                            plaintext
                        );
                        tag[tag_len - 1] ^= 1;
                        assert!(headers.decrypt(&key, aad, &ciphertext, &tag).is_err());
                    }
                }
            }
        }
    }

    #[test]
    fn grouped_keystream_preserves_every_nonce_width_and_tail() {
        let key = core::array::from_fn(|i| (i * 19 + 3) as u8);
        let nonce: [u8; 13] = core::array::from_fn(|i| (i * 23 + 197) as u8);
        let cipher = Sm4::new((&key).into());
        let input: Vec<_> = (0..(65 * 64 + 63)).map(|i| (i * 47) as u8).collect();
        for nonce_len in 7..=13 {
            let headers = Headers::new(&nonce[..nonce_len], 16, true, input.len()).unwrap();
            let mut expected = input.clone();
            xor_counter_portable(&cipher, headers.counter0() + 1, &mut expected);
            for len in (128..192).chain([0, 63, 64, input.len()]) {
                let mut actual = input[..len].to_vec();
                apply_keystream(headers.counter0(), &key, &cipher, &mut actual);
                assert_eq!(
                    actual,
                    &expected[..len],
                    "nonce length {nonce_len}, payload {len}"
                );
            }
        }
    }

    #[test]
    fn a_group_crossing_the_low_word_carry_uses_the_full_counter() {
        let key = [0x72; 16];
        let cipher = Sm4::new((&key).into());
        let counter0 = 0x0763_bae4_2d90_15f1_1122_3344_ffff_fffdu128;
        let mut actual = [0x45; 129];
        let mut expected = actual;
        xor_counter_portable(&cipher, counter0 + 1, &mut expected);
        apply_keystream(counter0, &key, &cipher, &mut actual);
        assert_eq!(actual, expected);
    }

    #[test]
    fn aad_length_prefix_transitions() {
        for (len, expected) in [
            (0xfeff, &[0xfe, 0xff][..]),
            (0xff00, &[0xff, 0xfe, 0, 0, 0xff, 0]),
            (u64::from(u32::MAX), &[0xff, 0xfe, 0xff, 0xff, 0xff, 0xff]),
            (1_u64 << 32, &[0xff, 0xff, 0, 0, 0, 1, 0, 0, 0, 0]),
            (u64::MAX, &[0xff; 10]),
        ] {
            let (header, used) = aad_header(len);
            assert_eq!(&header[..used], expected);
            assert!(header[used..].iter().all(|&byte| byte == 0));
        }
    }
}
