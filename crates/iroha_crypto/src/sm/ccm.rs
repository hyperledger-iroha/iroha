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
/// presence of AAD and payload size. Validate their geometry once per message.
pub(super) struct Headers {
    counter0: u128,
    b0: [u8; BLOCK_SIZE],
    tag_len: usize,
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
        let mut prefix = [0; BLOCK_SIZE];
        prefix[0] = (l - 1) as u8;
        prefix[1..1 + nonce.len()].copy_from_slice(nonce);
        let counter0 = u128::from_be_bytes(prefix);
        let mut b0 = (counter0 | len as u128).to_be_bytes();
        b0[0] |= (u8::from(has_aad) << 6) | (((tag_len as u8 - 2) / 2) << 3);
        Ok(Self {
            counter0,
            b0,
            tag_len,
        })
    }

    fn apply_keystream(&self, cipher: &Sm4, buffer: &mut [u8]) {
        // The validated L-byte payload length also bounds the block count, so
        // adding the index cannot carry into the nonce on any pointer width.
        for (index, chunk) in buffer.chunks_mut(BLOCK_SIZE).enumerate() {
            let mut stream = (self.counter0 + 1 + index as u128).to_be_bytes();
            cipher.encrypt_block((&mut stream).into());
            for (byte, mask) in chunk.iter_mut().zip(stream) {
                *byte ^= mask;
            }
        }
    }

    fn masked_tag(&self, cipher: &Sm4, aad: &[u8], plaintext: &[u8]) -> [u8; BLOCK_SIZE] {
        let mut state = self.b0;
        cipher.encrypt_block((&mut state).into());
        if !aad.is_empty() {
            let (mut first, prefix_len) = aad_header(aad.len() as u64);
            let head_len = aad.len().min(BLOCK_SIZE - prefix_len);
            first[prefix_len..prefix_len + head_len].copy_from_slice(&aad[..head_len]);
            mac_update(cipher, &mut state, &first);
            mac_update(cipher, &mut state, &aad[head_len..]);
        }
        mac_update(cipher, &mut state, plaintext);
        let mut s0 = self.counter0.to_be_bytes();
        cipher.encrypt_block((&mut s0).into());
        for (byte, mask) in state.iter_mut().zip(s0) {
            *byte ^= mask;
        }
        state
    }

    pub(super) fn encrypt(
        &self,
        key: &[u8; 16],
        aad: &[u8],
        plaintext: &[u8],
    ) -> (Vec<u8>, Vec<u8>) {
        let cipher = Sm4::new(key.into());
        let tag = self.masked_tag(&cipher, aad, plaintext);
        let mut ciphertext = plaintext.to_vec();
        self.apply_keystream(&cipher, &mut ciphertext);
        (ciphertext, tag[..self.tag_len].to_vec())
    }

    pub(super) fn decrypt(
        &self,
        key: &[u8; 16],
        aad: &[u8],
        ciphertext: &[u8],
        tag: &[u8],
    ) -> Result<Vec<u8>, Error> {
        let cipher = Sm4::new(key.into());
        let mut plaintext = ciphertext.to_vec();
        self.apply_keystream(&cipher, &mut plaintext);
        let expected = self.masked_tag(&cipher, aad, &plaintext);
        if bool::from(expected[..self.tag_len].ct_eq(tag)) {
            Ok(plaintext)
        } else {
            plaintext.zeroize();
            Err(Error::Other("SM4-CCM decryption failed".into()))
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

// XOR with the zero-padded last block by leaving the rest of the state intact.
fn mac_update(cipher: &Sm4, state: &mut [u8; BLOCK_SIZE], data: &[u8]) {
    for chunk in data.chunks(BLOCK_SIZE) {
        for (byte, input) in state.iter_mut().zip(chunk) {
            *byte ^= input;
        }
        cipher.encrypt_block((&mut *state).into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
