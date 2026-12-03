//! SM3(counter || input) expansion and the parameter-set-specific samplers.

use sm3::{Digest, Sm3};
use zeroize::{Zeroize, Zeroizing};

use crate::math::{GAMMA1, K, L, Matrix, N, Poly, Q};

fn digest(counter: u32, parts: &[&[u8]]) -> [u8; 32] {
    #[cfg(all(feature = "simd", target_arch = "aarch64"))]
    {
        // All sampling inputs fit this bound. Stream large messages directly.
        let mut input = Zeroizing::new([0u8; 544]);
        let mut pos = 4usize;
        input[..4].copy_from_slice(&counter.to_be_bytes());
        let fits = parts.iter().all(|part| {
            if part.len() > input.len() - pos {
                return false;
            }
            input[pos..pos + part.len()].copy_from_slice(part);
            pos += part.len();
            true
        });
        if fits && let Some(hash) = sm3_neon::digest(&input[..pos]) {
            return hash;
        }
    }
    let mut hash = Sm3::new();
    hash.update(counter.to_be_bytes());
    for part in parts {
        hash.update(part);
    }
    hash.finalize().into()
}

pub(crate) fn expand(parts: &[&[u8]], out: &mut [u8]) {
    for (counter, block) in out.chunks_mut(32).enumerate() {
        let mut bytes = digest(counter as u32, parts);
        block.copy_from_slice(&bytes[..block.len()]);
        bytes.zeroize();
    }
}

/// SM3 expansion under the reference sampler's one-byte page suffix.
struct Stream<'a> {
    input: &'a [u8],
    label: &'a [u8],
    page: u8,
    last_page: u8,
    page_size: usize,
    next_page_size: usize,
    pos: usize,
    block: [u8; 32],
}

impl Drop for Stream<'_> {
    fn drop(&mut self) {
        self.block.zeroize();
    }
}

impl<'a> Stream<'a> {
    fn new(input: &'a [u8], label: &'a [u8], page_size: usize) -> Self {
        Self {
            input,
            label,
            page: 0,
            last_page: 0,
            page_size,
            next_page_size: page_size,
            pos: 0,
            block: [0; 32],
        }
    }

    fn byte(&mut self) -> Option<u8> {
        if self.pos == self.page_size {
            if self.page == self.last_page {
                return None;
            }
            self.page += 1;
            self.pos = 0;
            self.page_size = self.next_page_size;
        }
        let offset = self.pos % 32;
        if offset == 0 {
            self.block = digest(
                (self.pos / 32) as u32,
                &[self.input, self.label, &[self.page]],
            );
        }
        self.pos += 1;
        Some(self.block[offset])
    }

    fn extend_if_needed(&mut self, threshold: usize, bytes: usize) {
        if self.page_size - self.pos < threshold {
            self.last_page = 1;
            self.next_page_size = bytes;
        }
    }
}

pub(crate) fn matrix(rho: &[u8]) -> Option<Matrix> {
    let mut result = [[[0; N]; L]; K];
    for (row, polys) in result.iter_mut().enumerate() {
        for (col, poly) in polys.iter_mut().enumerate() {
            let label = [(row + (col << 4)) as u8];
            let mut stream = Stream::new(rho, &label, 1008);
            for (i, coefficient) in poly.iter_mut().enumerate() {
                if i == 225 {
                    stream.extend_if_needed(258, 168);
                }
                loop {
                    let value = i32::from_le_bytes([
                        stream.byte()?,
                        stream.byte()?,
                        stream.byte()? & 0x3f,
                        0,
                    ]);
                    if value < Q {
                        *coefficient = value;
                        break;
                    }
                }
            }
        }
    }
    Some(result)
}

pub(crate) fn noise_vectors(seed: &[u8]) -> Option<([Poly; L], [Poly; K])> {
    let mut s1 = Zeroizing::new([[0; N]; L]);
    for (row, coeffs) in s1.iter_mut().enumerate() {
        let label = [row as u8];
        let mut stream = Stream::new(seed, &label, 272);
        let mut pos = 0;
        while pos < N {
            let word = u32::from_le_bytes([stream.byte()?, stream.byte()?, stream.byte()?, 0]);
            for shift in (0..24).step_by(3) {
                let digit = ((word >> shift) & 7).cast_signed();
                if digit <= 4 {
                    coeffs[pos] = 2 - digit;
                    pos += 1;
                    if pos == N {
                        break;
                    }
                }
            }
        }
    }
    let mut s2 = Zeroizing::new([[0; N]; K]);
    for (row, coeffs) in s2.iter_mut().enumerate() {
        let label = [(row + L) as u8];
        let mut stream = Stream::new(seed, &label, 272);
        // The reference discards the unused nibble when the first 223 coefficients are full.
        let (first, last) = coeffs.split_at_mut(223);
        for dst in [first, last] {
            let mut out = dst.iter_mut();
            let mut slot = out.next();
            while slot.is_some() {
                let byte = stream.byte()?;
                for digit in [byte & 15, byte >> 4] {
                    if digit <= 10
                        && let Some(coeff) = slot.take()
                    {
                        *coeff = 5 - i32::from(digit);
                        slot = out.next();
                    }
                }
            }
            if stream.page == 0 {
                stream.extend_if_needed(85, 136);
            }
        }
    }
    Some((*s1, *s2))
}

pub(crate) fn mask(key: &[u8], mu: &[u8], nonce: u16) -> Poly {
    let mut bytes = Zeroizing::new([0; 640]);
    expand(&[key, mu, &nonce.to_le_bytes()], bytes.as_mut());
    let mut poly = [0; N];
    for (pair, chunk) in poly
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(bytes.as_chunks::<5>().0)
    {
        let first = i32::from_le_bytes([chunk[0], chunk[1], chunk[2] & 3, 0]);
        let second = (i32::from_le_bytes([chunk[2], chunk[3], chunk[4], 0]) >> 4) & 0x3ffff;
        *pair = [GAMMA1 - 1 - first, GAMMA1 - 1 - second];
    }
    poly
}

pub(crate) fn challenge(mu: &[u8; 48], high: &[Poly; K]) -> Option<Poly> {
    let mut input = [0; 48 + K * 96];
    input[..48].copy_from_slice(mu);
    for (poly, bytes) in high.iter().zip(input[48..].chunks_exact_mut(96)) {
        for (digits, chunk) in poly
            .as_chunks::<8>()
            .0
            .iter()
            .zip(bytes.as_chunks_mut::<3>().0)
        {
            let word = digits
                .iter()
                .rev()
                .fold(0u32, |acc, &digit| (acc << 3) | digit as u32);
            chunk.copy_from_slice(&word.to_le_bytes()[..3]);
        }
    }
    let mut stream = Stream::new(&input, &[], 136);
    stream.last_page = u8::MAX;
    let mut sign_bytes = [0; 8];
    for byte in &mut sign_bytes {
        *byte = stream.byte()?;
    }
    let mut signs = u64::from_le_bytes(sign_bytes);
    let mut poly = [0; N];
    for i in N - 60..N {
        let mut b = usize::from(stream.byte()?);
        while b > i {
            b = usize::from(stream.byte()?);
        }
        poly[i] = poly[b];
        poly[b] = 1 - 2 * (signs & 1) as i32;
        signs >>= 1;
    }
    Some(poly)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_stream_extends_only_when_the_reference_requests_an_extra_page() {
        let mut stream = Stream::new(b"seed", b"label", 32);
        stream.extend_if_needed(32, 1);
        assert!((0..32).all(|_| stream.byte().is_some()));
        assert_eq!(stream.byte(), None);
        stream.extend_if_needed(1, 1);
        assert_eq!(
            stream.byte(),
            Some(digest(0, &[b"seed", b"label", &[1]])[0])
        );
        assert_eq!(stream.byte(), None);
    }
}
