//! FIPS 204 polynomial primitives with portable and Arm NEON transforms.
//!
//! This module deliberately owns its Rust data structures. Nothing here is passed across an FFI
//! boundary, so changing an upstream C implementation cannot invalidate Rust layout assumptions.
// These conversions and index loops mirror FIPS 204's explicitly fixed-width
// polynomial arithmetic and byte encodings.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    clippy::needless_range_loop,
    clippy::similar_names,
    clippy::unreadable_literal
)]
use core::array;
use sha3::digest::{ExtendableOutput, Update, XofReader};
#[cfg(test)]
use shake::Shake128;
use shake::Shake256;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};
#[cfg(all(feature = "simd", target_arch = "aarch64"))]
#[path = "mldsa_matrix_pair.rs"]
pub(super) mod matrix_pair;

#[cfg(all(feature = "simd", target_arch = "aarch64", target_feature = "neon"))]
#[path = "mldsa_ntt_neon.rs"]
mod ntt_neon;
#[cfg(any(
    test,
    not(all(feature = "simd", target_arch = "aarch64", target_feature = "neon"))
))]
#[path = "mldsa_ntt_scalar.rs"]
mod ntt_scalar;
#[cfg(all(
    test,
    feature = "simd",
    target_arch = "aarch64",
    target_feature = "neon"
))]
use ntt_neon::invntt_for_verification;
#[cfg(all(feature = "simd", target_arch = "aarch64", target_feature = "neon"))]
use ntt_neon::{finish_verification_ntt, invntt_tomont, ntt};
#[cfg(not(all(feature = "simd", target_arch = "aarch64", target_feature = "neon")))]
use ntt_scalar::{finish_verification_ntt, invntt_for_verification, invntt_tomont, ntt};

#[cfg(all(
    feature = "simd",
    target_arch = "aarch64",
    target_feature = "neon",
    target_endian = "little"
))]
#[path = "mldsa_decode_neon.rs"]
mod decode;
#[cfg(not(all(
    feature = "simd",
    target_arch = "aarch64",
    target_feature = "neon",
    target_endian = "little"
)))]
mod decode {
    use super::{Poly, Q, unpack_poly_into};

    /// Retain accepted 23-bit candidates in stream order. For 0 ≤ x < 2²³
    /// the sign bit of Q − 1 − x is set exactly when x is rejected. OR the
    /// differences to copy each intact group with one test. Read a whole
    /// group before writing it, since the destination can overlap the source.
    #[inline(never)]
    pub(super) fn compact_uniform(groups: &mut [[i32; 8]]) -> usize {
        let mut dst = 0;
        for i in 0..groups.len() {
            let values = groups[i];
            let out = groups.as_flattened_mut();
            if values.into_iter().fold(0, |mask, x| mask | (Q - 1 - x)) >= 0 {
                out[dst..dst + 8].copy_from_slice(&values);
                dst += 8;
            } else {
                for x in values {
                    out[dst] = x;
                    dst += usize::from(x < Q);
                }
            }
        }
        dst
    }

    /// Decode raw 10-bit t1. The verification transform supplies the scale.
    pub(super) fn unpack_t1_into(input: &[u8], poly: &mut Poly) {
        unpack_poly_into::<4, 5>(poly, input, |value| value as i32);
    }

    pub(in super::super) fn unpack_z_into(input: &[u8], gamma1: i32, poly: &mut Poly) {
        let decode = |value| gamma1 - value as i32;
        if gamma1 == 1 << 17 {
            unpack_poly_into::<4, 9>(poly, input, decode);
        } else {
            unpack_poly_into::<2, 5>(poly, input, decode);
        }
    }
}
use decode::compact_uniform;
pub(super) use decode::unpack_z_into;

pub(super) const N: usize = 256;
const Q: i32 = 8_380_417;
const D: u32 = 13;
pub(super) const T0_BOUND: i32 = 1 << (D - 1);
pub(super) const T1_PACKED_BYTES: usize = N * 10 / 8;
const QINV: u64 = 58_728_449;
// FIPS 204 Algorithms 41/42 use the powers of 1753 in eight-bit reversed
// order. Start at R = 2^32 for Montgomery form. Each residue has exactly
// one even representative in (-q, q), so its signed low-word correction is
// divisible by two in the NEON kernel. Both kernels use the same table.
const ZETAS: [i32; N] = {
    assert!(N == 256);
    let mut roots = [0; N];
    let mut power = (1_i64 << 32) % Q as i64;
    let mut i = 1;
    while i < N {
        power = power * 1753 % Q as i64;
        let root = power as i32;
        roots[(i as u8).reverse_bits() as usize] = if root & 1 == 0 { root } else { root - Q };
        i += 1;
    }
    roots
};
// R²/N mod q compensates for the pointwise product and the inverse transform.
const INVERSE_SCALE: i32 = ((1_u64 << (64 - N.ilog2())) % Q as u64) as i32;

// In the final inverse butterfly let T = −ζ₁ and S = R²/N. On the difference
// branch, REDC(REDC(x·T)·S) ≡ REDC(x·(T·R/N)) mod q. Choose the even
// representative of T·R/N for both backends. The sum still uses S directly.
// Verification accepts any representative in (−q,q), as checked by the
// inverse bound test. Signing keeps its exact representatives for norm tests.
const VERIFICATION_ROOT: i32 = {
    let scale = 1_i64 << (32 - N.ilog2());
    let root = (-(ZETAS[1] as i64) * scale).rem_euclid(Q as i64) as i32;
    if root & 1 == 0 { root } else { root - Q }
};

#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub(super) struct Poly {
    pub(super) coeffs: [i32; N],
}
impl Default for Poly {
    fn default() -> Self {
        Self { coeffs: [0; N] }
    }
}
// Each owned Poly zeroizes its coefficients on drop, including during
// unwinding. Keep the explicit Zeroize implementation for a live vector.
#[derive(Clone, PartialEq, Eq, Zeroize)]
pub(super) struct PolyVec<const M: usize> {
    pub(super) polys: [Poly; M],
}
impl<const M: usize> Default for PolyVec<M> {
    fn default() -> Self {
        Self {
            polys: array::from_fn(|_| Poly::default()),
        }
    }
}
#[inline]
fn montgomery_reduce(a: i64) -> i32 {
    let t = (a as u64).wrapping_mul(QINV) as u32 as i32;
    ((a - i64::from(t) * i64::from(Q)) >> 32) as i32
}
#[inline]
fn caddq(a: i32) -> i32 {
    a + ((a >> 31) & Q)
}
/// Write a Montgomery root as f·2^32 + k·q using a signed low word k.
/// The inverse scale and the representatives in ZETAS are all even, so
/// k is even too. NEON uses k/2 in its doubling multiply.
const fn root_factors(root: i32) -> [i32; 2] {
    assert!(root & 1 == 0 && root.abs() < Q);
    let k = root.wrapping_mul(QINV as i32);
    let f = ((root as i64 - k as i64 * Q as i64) >> 32) as i32;
    [f, k]
}
fn poly_pointwise_montgomery(out: &mut Poly, a: &Poly, b: &Poly) {
    for i in 0..N {
        out.coeffs[i] = montgomery_reduce(i64::from(a.coeffs[i]) * i64::from(b.coeffs[i]));
    }
}
#[cfg(test)]
fn shake128_reader(seed: &[u8; 32], nonce: u16) -> impl XofReader {
    let mut state = Shake128::default();
    state.update(seed);
    state.update(&nonce.to_le_bytes());
    state.finalize_xof()
}
fn shake256_reader(seed: &[u8], nonce: u16) -> impl XofReader {
    let mut state = Shake256::default();
    state.update(seed);
    state.update(&nonce.to_le_bytes());
    state.finalize_xof()
}
// SHAKE128 emits 21 little-endian words per permutation, i.e. 56 three-byte candidates.
const RATE_WORDS: usize = 168 / 8;
pub(super) const MIN_SQUEEZES: usize = N.div_ceil(RATE_WORDS * 8 / 3);
/// Bytes per SHAKE256 absorption block in the verification transcript.
pub(super) const KEY_RATE: usize = 136;

/// One padded absorption block for SHAKE128(rho || column || row).
fn matrix_prefix(rho: &[u8; 32]) -> keccak::State1600 {
    let mut state = [0; 25];
    for (word, bytes) in state.iter_mut().zip(rho.as_chunks::<8>().0) {
        *word = u64::from_le_bytes(*bytes);
    }
    state[4] = 0x1f << 16; // SHAKE suffix after the two nonce bytes.
    state[RATE_WORDS - 1] = 1 << 63;
    state
}

/// Decode eight consecutive 23-bit candidates from three little-endian words.
#[inline]
fn uniform_candidates([a, b, c]: [u64; 3]) -> [i32; 8] {
    [
        a,
        a >> 24,
        (a >> 48) | (b << 16),
        b >> 8,
        b >> 32,
        (b >> 56) | (c << 8),
        c >> 16,
        c >> 40,
    ]
    .map(|word| (word & 0x7f_ffff) as i32)
}

/// Accept RejNTTPoly candidates in stream order, stopping when the polynomial is full.
#[inline]
fn read_uniform_coefficients(block: impl Iterator<Item = [u64; 3]>, mut out: &mut [i32]) -> usize {
    let initial = out.len();
    for group in block {
        if out.is_empty() {
            break;
        }
        let candidates = uniform_candidates(group);
        if out.len() >= 8 && candidates.iter().all(|&value| value < Q) {
            let (dst, tail) = out.split_at_mut(8);
            dst.copy_from_slice(&candidates);
            out = tail;
        } else {
            for value in candidates {
                if out.is_empty() {
                    return initial;
                }
                if value < Q {
                    out[0] = value;
                    out = &mut out[1..];
                }
            }
        }
    }
    initial - out.len()
}

/// Most rates have no rejections. Validate all complete groups with a
/// single maximum, compacting the decoded prefix only on rejection.
/// Only the returned prefix of the scratch buffer is valid.
#[inline]
fn read_uniform_rate(state: &keccak::State1600, out: &mut [i32]) -> usize {
    let words = state[..RATE_WORDS].as_chunks::<3>().0;
    let groups = words.len().min(out.len() / 8);
    let mut largest = 0;
    for (&group, dst) in words.iter().zip(out.as_chunks_mut::<8>().0.iter_mut()) {
        *dst = uniform_candidates(group);
        largest = largest.max(*dst.iter().max().expect("eight coefficients"));
    }
    let count = if largest >= Q {
        compact_uniform(&mut out.as_chunks_mut::<8>().0[..groups])
    } else {
        8 * groups
    };
    if groups == words.len() || count == out.len() {
        return count;
    }
    count + read_uniform_coefficients(words[groups..].iter().copied(), &mut out[count..])
}

/// SHAKE128(rho || column || row) fits one padded absorption block.
/// Each permutation exposes 21 rate words, enough for 56 candidates.
fn poly_uniform_into(prefix: &keccak::State1600, nonce: u16, dst: &mut [i32; N]) {
    let mut state = *prefix;
    state[4] |= u64::from(nonce);
    keccak::Keccak::new().with_f1600(|permute| {
        let mut count = 0;
        while count < N {
            permute(&mut state);
            count += read_uniform_rate(&state, &mut dst[count..]);
        }
    });
}

fn poly_uniform_eta(eta: i32, seed: &[u8; 64], nonce: u16) -> Poly {
    debug_assert!(eta == 2 || eta == 4);
    let mut reader = shake256_reader(seed, nonce);
    let mut result = Poly::default();
    let mut block = Zeroizing::new([0_u8; 136]);
    let mut count = 0;
    loop {
        reader.read(block.as_mut());
        for &byte in block.iter() {
            for nibble in [byte & 0x0f, byte >> 4] {
                // RejBoundedPoly accepts three copies of each residue
                // modulo five for eta=2 and one copy modulo nine for eta=4.
                // A rejected nibble leaves the cursor in place, so the
                // next accepted nibble overwrites its provisional value.
                let (candidate, limit) = if eta == 2 {
                    (nibble % 5, 15)
                } else {
                    (nibble, 9)
                };
                result.coeffs[count] = eta - i32::from(candidate);
                count += usize::from(nibble < limit);
                if count == N {
                    return result;
                }
            }
        }
    }
}
fn poly_uniform_gamma1(out: &mut Poly, gamma1: i32, seed: &[u8; 64], nonce: u16) {
    let mut buffer = Zeroizing::new([0_u8; N * 20 / 8]);
    let encoded = &mut buffer[..z_packed_bytes(gamma1)];
    shake256_reader(seed, nonce).read(encoded);
    // ExpandMask and the signature response use the same BitUnpack bounds.
    unpack_z_into(encoded, gamma1, out);
}
/// Independent, byte-oriented reference for all matrix samplers.
#[cfg(test)]
fn matrix_entry(rho: &[u8; 32], row: usize, column: usize) -> Poly {
    let mut reader = shake128_reader(rho, ((row as u16) << 8) | column as u16);
    Poly {
        coeffs: array::from_fn(|_| {
            loop {
                let mut bytes = [0; 3];
                reader.read(&mut bytes);
                let value = i32::from_le_bytes([bytes[0], bytes[1], bytes[2] & 0x7f, 0]);
                if value < Q {
                    break value;
                }
            }
        }),
    }
}
/// ExpandA samples independent streams for each (row, column). Every suite
/// has an even row count, including the suites with an odd number of columns.
fn sample_rows<const L: usize>(
    rho: &[u8; 32],
    first: usize,
    mut consume: impl FnMut(usize, [&[i32; N]; 2]),
) {
    let prefix = matrix_prefix(rho);
    let mut pair = [[0; N]; 2];
    #[cfg(all(feature = "simd", target_arch = "aarch64"))]
    if matrix_pair::has_sha3() {
        for column in 0..L {
            matrix_pair::sample_pair(&prefix, first, column, &mut pair);
            consume(column, pair.each_ref());
        }
        return;
    }
    for column in 0..L {
        for (offset, dst) in pair.iter_mut().enumerate() {
            poly_uniform_into(
                &prefix,
                (((first + offset) as u16) << 8) | column as u16,
                dst,
            );
        }
        consume(column, pair.each_ref());
    }
}

pub(super) fn matrix_expand<const K: usize, const L: usize>(rho: &[u8; 32]) -> [PolyVec<L>; K] {
    let mut matrix = array::from_fn(|_| PolyVec::<L>::default());
    matrix_expand_into(rho, &mut matrix);
    matrix
}

pub(super) fn matrix_expand_into<const K: usize, const L: usize>(
    rho: &[u8; 32],
    matrix: &mut [PolyVec<L>; K],
) {
    const { assert!(K.is_multiple_of(2)) };
    for (pair, rows) in matrix.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        sample_rows::<L>(rho, 2 * pair, |column, entries| {
            for (row, entry) in rows.iter_mut().zip(entries) {
                row.polys[column].coeffs = *entry;
            }
        });
    }
}
pub(super) fn vec_uniform_eta<const M: usize>(eta: i32, seed: &[u8; 64], nonce: u16) -> PolyVec<M> {
    PolyVec {
        polys: array::from_fn(|i| poly_uniform_eta(eta, seed, nonce.wrapping_add(i as u16))),
    }
}
pub(super) fn vec_uniform_gamma1<const L: usize>(
    out: &mut PolyVec<L>,
    gamma1: i32,
    seed: &[u8; 64],
    nonce: u16,
) {
    let mut next = (L as u16).wrapping_mul(nonce);
    let remaining = out.polys.as_mut_slice();
    #[cfg(all(feature = "simd", target_arch = "aarch64"))]
    let remaining = if matrix_pair::has_sha3() {
        let (pairs, tail) = remaining.as_chunks_mut::<2>();
        for pair in pairs {
            matrix_pair::expand_mask(pair, gamma1, seed, next);
            next = next.wrapping_add(2);
        }
        tail
    } else {
        remaining
    };
    for entry in remaining {
        poly_uniform_gamma1(entry, gamma1, seed, next);
        next = next.wrapping_add(1);
    }
}
pub(super) fn vec_ntt<const M: usize>(value: &mut PolyVec<M>) {
    for poly in &mut value.polys {
        ntt(poly);
    }
}
pub(super) fn vec_invntt_tomont<const M: usize>(value: &mut PolyVec<M>) {
    for poly in &mut value.polys {
        invntt_tomont(poly);
    }
}
pub(super) fn vec_caddq<const M: usize>(value: &mut PolyVec<M>) {
    for poly in &mut value.polys {
        for coeff in &mut poly.coeffs {
            *coeff = caddq(*coeff);
        }
    }
}
pub(super) fn vec_add<const M: usize>(a: &mut PolyVec<M>, b: &PolyVec<M>) {
    for (x, y) in a.polys.iter_mut().zip(&b.polys) {
        for (u, &v) in x.coeffs.iter_mut().zip(&y.coeffs) {
            *u += v;
        }
    }
}
pub(super) fn vec_sub<const M: usize>(a: &mut PolyVec<M>, b: &PolyVec<M>) {
    for (x, y) in a.polys.iter_mut().zip(&b.polys) {
        for (u, &v) in x.coeffs.iter_mut().zip(&y.coeffs) {
            *u -= v;
        }
    }
}
/// Multiply in the transform domain and immediately invert each product.
pub(super) fn challenge_products<const M: usize>(
    out: &mut PolyVec<M>,
    challenge: &Poly,
    secret: &PolyVec<M>,
) {
    for (product, entry) in out.polys.iter_mut().zip(&secret.polys) {
        poly_pointwise_montgomery(product, challenge, entry);
        invntt_tomont(product);
    }
}
/// One unreduced frequency of a resident matrix row. Up to seven products
/// with |A_ij| < 2^23 and |v_j| <= 2^31 fit in 57 bits of magnitude.
#[inline]
pub(super) fn row_dot<const L: usize>(row: &PolyVec<L>, value: &PolyVec<L>, i: usize) -> i64 {
    const { assert!(L <= 7) };
    let mut sum = 0_i64;
    for j in 0..L {
        sum += i64::from(row.polys[j].coeffs[i]) * i64::from(value.polys[j].coeffs[i]);
    }
    sum
}

pub(super) fn matrix_pointwise<const K: usize, const L: usize>(
    matrix: &[PolyVec<L>; K],
    value: &PolyVec<L>,
    result: &mut PolyVec<K>,
) {
    for (out, row) in result.polys.iter_mut().zip(matrix) {
        for i in 0..N {
            out.coeffs[i] = montgomery_reduce(row_dot(row, value, i));
        }
    }
}
/// Stream two matrix rows at a time, consuming each polynomial immediately.
/// The caller supplies a guarded accumulator when working with secrets.
/// Public verification uses ordinary scratch and subtracts c·t1 before REDC.
pub(super) fn matrix_product_rows<const K: usize, const L: usize>(
    rho: &[u8; 32],
    value: &PolyVec<L>,
    sums: &mut [[i64; N]; 2],
    mut consume: impl FnMut(usize, &[i64; N]),
) {
    const { assert!(K.is_multiple_of(2) && L <= 7) };
    for first in (0..K).step_by(2) {
        sums.fill([0; N]);
        sample_rows::<L>(rho, first, |column, entries| {
            let input = &value.polys[column].coeffs;
            for (sum, entry) in sums.iter_mut().zip(entries) {
                for i in 0..N {
                    sum[i] += i64::from(entry[i]) * i64::from(input[i]);
                }
            }
        });
        for (lane, sum) in sums.iter().enumerate() {
            consume(first + lane, sum);
        }
    }
}

pub(super) fn matrix_pointwise_from_seed<const K: usize, const L: usize>(
    rho: &[u8; 32],
    value: &PolyVec<L>,
) -> PolyVec<K> {
    let mut result = PolyVec::<K>::default();
    let mut sums = Zeroizing::new([[0_i64; N]; 2]);
    matrix_product_rows::<K, L>(rho, value, &mut sums, |row, sum| {
        for (coeff, &x) in result.polys[row].coeffs.iter_mut().zip(sum) {
            *coeff = montgomery_reduce(x);
        }
    });
    result
}
pub(super) fn vec_chknorm<const M: usize>(value: &PolyVec<M>, bound: i32) -> bool {
    if bound > (Q - 1) / 8 || bound <= 0 {
        return true;
    }
    // A fixed-width maximum lets the compiler use vector absolute values
    // and avoids an early exit at a secret-dependent coefficient.
    // Start at zero so the vector loop can include coefficient zero.
    value
        .polys
        .iter()
        .map(|poly| {
            poly.coeffs
                .iter()
                .map(|x| x.unsigned_abs())
                .fold(0, u32::max)
        })
        .max()
        .unwrap_or(0)
        >= bound as u32
}
pub(super) fn vec_power2round<const M: usize>(value: &PolyVec<M>) -> (PolyVec<M>, PolyVec<M>) {
    let mut high = PolyVec::default();
    let mut low = PolyVec::default();
    for i in 0..M {
        for j in 0..N {
            let high_coeff = (value.polys[i].coeffs[j] + T0_BOUND - 1) >> D;
            high.polys[i].coeffs[j] = high_coeff;
            low.polys[i].coeffs[j] = value.polys[i].coeffs[j] - (high_coeff << D);
        }
    }
    (high, low)
}
fn decompose(gamma2: i32, value: i32) -> (i32, i32) {
    let mut high = (value + 127) >> 7;
    if gamma2 == (Q - 1) / 32 {
        high = (high * 1025 + (1 << 21)) >> 22;
        high &= 15;
    } else {
        debug_assert_eq!(gamma2, (Q - 1) / 88);
        high = (high * 11275 + (1 << 23)) >> 24;
        high ^= ((43 - high) >> 31) & high;
    }
    let mut low = value - high * 2 * gamma2;
    low -= (((Q - 1) / 2 - low) >> 31) & Q;
    (high, low)
}
/// Split the inverse transform in place, leaving the low part in the input.
pub(super) fn vec_decompose<const M: usize>(
    gamma2: i32,
    low: &mut PolyVec<M>,
    high: &mut PolyVec<M>,
) {
    for (lo, hi) in low.polys.iter_mut().zip(&mut high.polys) {
        for (x, y) in lo.coeffs.iter_mut().zip(&mut hi.coeffs) {
            (*y, *x) = decompose(gamma2, caddq(*x));
        }
    }
}
// MakeHint for the signer's decomposed high and adjusted low coefficients.
#[inline]
fn make_hint(gamma2: i32, low: i32, high: i32) -> bool {
    (low > gamma2) | (low < -gamma2) | ((low == -gamma2) & (high != 0))
}
pub(super) fn hint_weight<const K: usize>(
    gamma2: i32,
    low: &PolyVec<K>,
    high: &PolyVec<K>,
) -> usize {
    // Count the complete candidate before writing any data-dependent indices.
    low.polys
        .iter()
        .zip(&high.polys)
        .map(|(low, high)| {
            low.coeffs
                .iter()
                .zip(&high.coeffs)
                .map(|(&lo, &hi)| usize::from(make_hint(gamma2, lo, hi)))
                .sum::<usize>()
        })
        .sum()
}
pub(super) fn poly_challenge(tau: usize, seed: &[u8]) -> Poly {
    let mut state = Shake256::default();
    state.update(seed);
    let mut reader = state.finalize_xof();
    challenge_from_blocks(tau, |block| reader.read(block))
}

/// FIPS 204 SampleInBall reads its sign bits once, then consumes rejection
/// samples in stream order, squeezing another SHAKE256 block only as needed.
fn challenge_from_blocks(tau: usize, mut read: impl FnMut(&mut [u8; 136])) -> Poly {
    let mut block = [0u8; 136];
    read(&mut block);
    let signs = u64::from_le_bytes(*block.first_chunk::<8>().expect("SHAKE256 sign bytes"));
    // Draw i consumes sign bit i − (256 − tau). Since 256 is a
    // multiple of 64, rotating once by tau aligns each sign to i mod 64.
    debug_assert!(tau <= u64::BITS as usize);
    let signs = signs.rotate_right(tau as u32);
    let mut result = Poly::default();
    let mut i = N - tau;
    let mut bytes = &block[8..];
    if i == N {
        return result;
    }
    loop {
        for &byte in bytes {
            let selected = usize::from(byte);
            let accepted = selected <= i;
            // Before this draw only indices below i can be nonzero. If
            // selected exceeds i both slots are zero, so the same updates
            // leave both untouched. Advance the sign position only on acceptance.
            let coeff = result.coeffs[selected];
            result.coeffs[i] = coeff;
            let sign = 1 - 2 * (signs.wrapping_shr(i as u32) & 1) as i32;
            result.coeffs[selected] = if accepted { sign } else { 0 };
            i += usize::from(accepted);
            if i == N {
                return result;
            }
        }
        read(&mut block);
        bytes = &block;
    }
}

/// Verification multiplies ĉ and t̂₁ in the order expected by its INTT.
/// For a prepared key the matrix and response also use this order.
#[cfg(all(feature = "simd", target_arch = "aarch64", target_feature = "neon"))]
pub(super) use ntt_neon::{verification_ntt, verification_order};
#[cfg(not(all(feature = "simd", target_arch = "aarch64", target_feature = "neon")))]
pub(super) use poly_ntt as verification_ntt;
/// The portable kernel already consumes the sampled matrix in FIPS order.
#[cfg(not(all(feature = "simd", target_arch = "aarch64", target_feature = "neon")))]
pub(super) fn verification_order(_: &mut Poly) {}

// The first two NTT levels evaluate at roots ζ₂, −ζ₂, ζ₃, −ζ₃.
// Center a multiple of (1, ζ₁, ζ₂, ζ₃) modulo q for that evaluation.
// Each root factor f represents the ordinary root since R·ζ = R·f + k·q.
const fn scaled_roots(scale: i32) -> [i32; 4] {
    let q = Q as i64;
    let mut roots = [scale; 4];
    let mut i = 1;
    while i < 4 {
        let value = root_factors(ZETAS[i])[0] as i64 * scale as i64;
        roots[i] = ((value + q / 2).rem_euclid(q) - q / 2) as i32;
        i += 1;
    }
    roots
}

// The smallest positive multiplier minimizing the L1 norm gives
// (6109, −104439, −151502, −20497). Its norm is 282547. Multiplying
// by any four 10-bit fields therefore fits in i32 without reduction.
// The complementary scale only multiplies coefficients from {−1,0,1}.
const T1_ROOTS: [i32; 4] = scaled_roots(6109);
const CHALLENGE_ROOTS: [i32; 4] = scaled_roots(3_974_149);

/// Merge the first two levels and the scale into a single four-point evaluation.
/// ζ₁ = ζ₂², ζ₃ = ζ₂³ and ζ₁ζ₃ = −ζ₂. The first two output quarters
/// use x + z ± r, and the last two use x − z ± s. Inputs must be raw
/// 10-bit public fields or signed challenge coefficients, respectively.
#[inline]
fn scaled_ntt(poly: &mut Poly, [a0, a1, a2, a3]: [i32; 4]) {
    const {
        assert!(T1_ROOTS[0] as i64 * CHALLENGE_ROOTS[0] as i64 % Q as i64 == 1 << D);
    }
    let [a, b, c, d] = poly.coeffs.as_chunks_mut::<{ N / 4 }>().0 else {
        unreachable!()
    };
    for i in 0..N / 4 {
        let x = a[i] * a0;
        let z = c[i] * a1;
        let r = b[i] * a2 + d[i] * a3;
        let s = b[i] * a3 + d[i] * a2;
        a[i] = x + z + r;
        b[i] = x + z - r;
        c[i] = x - z + s;
        d[i] = x - z - s;
    }
    finish_verification_ntt(poly);
}

/// Decode t1 without shifting. Its scale and the challenge scale multiply to 2^D modulo q.
pub(super) fn verification_t1(input: &[u8; T1_PACKED_BYTES], poly: &mut Poly) {
    decode::unpack_t1_into(input, poly);
    scaled_ntt(poly, T1_ROOTS);
}

/// Apply the complementary scale to the signed unit challenge.
pub(super) fn verification_challenge(poly: &mut Poly) {
    scaled_ntt(poly, CHALLENGE_ROOTS);
}

pub(super) fn poly_ntt(value: &mut Poly) {
    ntt(value);
}
fn eta_bits(eta: i32) -> usize {
    if eta == 2 { 3 } else { 4 }
}
fn gamma1_bits(gamma1: i32) -> usize {
    if gamma1 == 1 << 17 { 18 } else { 20 }
}
pub(super) fn eta_packed_bytes(eta: i32) -> usize {
    N * eta_bits(eta) / 8
}
pub(super) fn z_packed_bytes(gamma1: i32) -> usize {
    N * gamma1_bits(gamma1) / 8
}
pub(super) const fn w1_packed_bytes(gamma2: i32) -> usize {
    let bits = if gamma2 == (Q - 1) / 88 { 6 } else { 4 };
    N * bits / 8
}
/// Pack the smallest whole-byte group of equal-width fields at a time.
/// The widest group (eight 13-bit t0 coefficients) fits in one u128.
fn pack_poly<const FIELDS: usize, const BYTES: usize>(
    output: &mut [u8],
    poly: &Poly,
    encode: impl Fn(i32) -> u32,
) {
    const { assert!(BYTES <= 16 && (BYTES * 8).is_multiple_of(FIELDS) && N.is_multiple_of(FIELDS)) };
    let bits = BYTES * 8 / FIELDS;
    let mask = (1_u128 << bits) - 1;
    assert_eq!(output.len(), N / FIELDS * BYTES);
    for (dst, src) in output
        .as_chunks_mut::<BYTES>()
        .0
        .iter_mut()
        .zip(poly.coeffs.as_chunks::<FIELDS>().0)
    {
        let mut word = 0_u128;
        for (i, &x) in src.iter().enumerate() {
            word |= (u128::from(encode(x)) & mask) << (bits * i);
        }
        dst.copy_from_slice(&word.to_le_bytes()[..BYTES]);
    }
}

fn unpack_poly<const FIELDS: usize, const BYTES: usize>(
    input: &[u8],
    decode: impl Fn(u32) -> i32,
) -> (Poly, u32) {
    let mut poly = Poly::default();
    let maximum = unpack_poly_into::<FIELDS, BYTES>(&mut poly, input, decode);
    (poly, maximum)
}

fn unpack_poly_into<const FIELDS: usize, const BYTES: usize>(
    poly: &mut Poly,
    input: &[u8],
    decode: impl Fn(u32) -> i32,
) -> u32 {
    const { assert!(BYTES <= 16 && (BYTES * 8).is_multiple_of(FIELDS) && N.is_multiple_of(FIELDS)) };
    let bits = BYTES * 8 / FIELDS;
    let mask = (1_u128 << bits) - 1;
    assert_eq!(input.len(), N / FIELDS * BYTES);
    let mut maximum = 0;
    for (dst, src) in poly
        .coeffs
        .as_chunks_mut::<FIELDS>()
        .0
        .iter_mut()
        .zip(input.as_chunks::<BYTES>().0)
    {
        let mut bytes = [0; 16];
        bytes[..BYTES].copy_from_slice(src);
        let word = u128::from_le_bytes(bytes);
        for (i, x) in dst.iter_mut().enumerate() {
            let encoded = ((word >> (bits * i)) & mask) as u32;
            maximum = maximum.max(encoded);
            *x = decode(encoded);
        }
    }
    maximum
}

fn pack_t1(output: &mut [u8], value: &Poly) {
    pack_poly::<4, 5>(output, value, |coeff| coeff as u32);
}

#[cfg(test)]
fn unpack_t1_shifted(input: &[u8]) -> Poly {
    let mut result = Poly::default();
    decode::unpack_t1_into(input, &mut result);
    result.coeffs = result.coeffs.map(|x| x << D);
    result
}

#[cfg(test)]
pub(super) fn unpack_z(input: &[u8], gamma1: i32) -> Poly {
    let mut result = Poly::default();
    unpack_z_into(input, gamma1, &mut result);
    result
}

/// A completed frequency sum or its resident operands. Borrowing the
/// polynomials lets a decoded row and a prepared key use the same kernel
/// without copying coefficients or relying on the layout of `Poly`.
pub(super) enum VerificationDot<'a, const L: usize> {
    Streamed(&'a [i64; N]),
    Resident([&'a [i32; N]; L], &'a PolyVec<L>),
}

/// Both products in Â·ẑ − ĉ·t̂₁ have the same Montgomery scale. Subtract
/// before reducing so the entire frequency needs just one reduction.
/// Each t1 coefficient is read once, before its output is stored. For an
/// encoded key the product can overwrite t1 in place. Prepared keys supply
/// an immutable t1, shared across verifications. Both ĉ and t̂₁ always
/// use the verification NTT order. Â and ẑ use that order only for
/// prepared keys. Otherwise the dot arrives in FIPS frequency order.
/// The bound test below covers the full dot, correction and all INTT stages.
#[inline]
pub(super) fn verification_product<const L: usize>(
    row: &mut Poly,
    dot: VerificationDot<'_, L>,
    challenge: &Poly,
    prepared_t1: Option<&Poly>,
) {
    const { assert!(L <= 7 && N.is_multiple_of(16)) };
    #[cfg(all(
        feature = "simd",
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    ))]
    {
        use core::arch::aarch64::*;
        // Accumulate four independent vectors per column so the widening
        // multiply-adds can overlap. The full row still has one REDC per frequency.
        // SAFETY: all loads and stores stay within each 16-coefficient block.
        // N is divisible by 16 and NEON permits unaligned access.
        #[allow(unsafe_code)]
        unsafe {
            for base in (0..N).step_by(16) {
                let mut low = [vdupq_n_s64(0); 4];
                let mut high = [vdupq_n_s64(0); 4];
                match dot {
                    VerificationDot::Streamed(sums) => {
                        for i in 0..4 {
                            low[i] = vld1q_s64(sums.as_ptr().add(base + i * 4));
                            high[i] = vld1q_s64(sums.as_ptr().add(base + i * 4 + 2));
                        }
                    }
                    VerificationDot::Resident(matrix, z) => {
                        for j in 0..L {
                            let r = vld1q_s32_x4(matrix[j].as_ptr().add(base));
                            for (k, r) in [r.0, r.1, r.2, r.3].into_iter().enumerate() {
                                let v = vld1q_s32(z.polys[j].coeffs.as_ptr().add(base + 4 * k));
                                low[k] = vmlal_s32(low[k], vget_low_s32(r), vget_low_s32(v));
                                high[k] = vmlal_high_s32(high[k], r, v);
                            }
                        }
                    }
                }
                // An encoded matrix and its response remain in FIPS order.
                // Transpose each completed 4×4 dot once, before subtracting
                // ĉ·t̂₁. A prepared matrix and its response already use that order.
                if prepared_t1.is_none() {
                    let columns = |a, b| {
                        [
                            vzip1q_s64(low[a], low[b]),
                            vzip2q_s64(low[a], low[b]),
                            vzip1q_s64(high[a], high[b]),
                            vzip2q_s64(high[a], high[b]),
                        ]
                    };
                    (low, high) = (columns(0, 1), columns(2, 3));
                }
                for k in 0..4 {
                    let i = base + 4 * k;
                    let load = |p: &Poly| vld1q_s32(p.coeffs.as_ptr().add(i));
                    let (mut lo, mut hi) = (low[k], high[k]);
                    let c = load(challenge);
                    let t = load(prepared_t1.unwrap_or(row));
                    lo = vmlsl_s32(lo, vget_low_s32(c), vget_low_s32(t));
                    hi = vmlsl_high_s32(hi, c, t);
                    // The signed Montgomery correction uses the low 32 bits.
                    // Subtract the products in place, then extract both high halves.
                    let lower = vuzp1q_s32(vreinterpretq_s32_s64(lo), vreinterpretq_s32_s64(hi));
                    let correction = vmulq_n_s32(lower, QINV as i32);
                    lo = vmlsl_n_s32(lo, vget_low_s32(correction), Q);
                    hi = vmlsl_high_n_s32(hi, correction, Q);
                    let result = vuzp2q_s32(vreinterpretq_s32_s64(lo), vreinterpretq_s32_s64(hi));
                    vst1q_s32(row.coeffs.as_mut_ptr().add(i), result);
                }
            }
        }
    }
    #[cfg(not(all(
        feature = "simd",
        target_arch = "aarch64",
        target_feature = "neon",
        target_endian = "little"
    )))]
    for i in 0..N {
        let sum = match dot {
            VerificationDot::Streamed(sums) => sums[i],
            VerificationDot::Resident(matrix, z) => {
                let mut acc = 0_i64;
                for j in 0..L {
                    acc += i64::from(matrix[j][i]) * i64::from(z.polys[j].coeffs[i]);
                }
                acc
            }
        };
        let product =
            i64::from(challenge.coeffs[i]) * i64::from(prepared_t1.unwrap_or(row).coeffs[i]);
        row.coeffs[i] = montgomery_reduce(sum - product);
    }
}

/// Recover one row of w' and encode its hinted high bits (FIPS 204 Algorithm 8).
pub(super) fn pack_verified_w1(output: &mut [u8], az: &mut Poly, hints: &[u8], gamma2: i32) {
    #[cfg(all(target_arch = "aarch64", target_feature = "neon", feature = "simd"))]
    if gamma2 == (Q - 1) / 32 {
        let mut codes = ntt_neon::inverse_hint_bytes::<32>(az);
        for &i in hints {
            codes[usize::from(i)] ^= 8;
        }
        // For b = 8h + t with 0 ≤ t < 8, floor((7 − b)/16) = floor(−h/2).
        for (out, &[a, b]) in output.iter_mut().zip(codes.as_chunks::<2>().0) {
            *out = (7u8.wrapping_sub(a) >> 4) | (7u8.wrapping_sub(b) & 0xf0);
        }
    } else {
        debug_assert_eq!(gamma2, (Q - 1) / 88);
        let codes = ntt_neon::inverse_hint_bytes::<88>(az).map(|h| h as i8);
        encode_hinted_high_bits::<{ (Q - 1) / 88 }, true>(output, codes, hints);
    }
    #[cfg(not(all(target_arch = "aarch64", target_feature = "neon", feature = "simd")))]
    {
        invntt_for_verification(az);
        if gamma2 == (Q - 1) / 88 {
            encode_hinted_high_bits::<{ (Q - 1) / 88 }, false>(
                output,
                hint_codes::<{ (Q - 1) / 88 }>(az),
                hints,
            );
        } else {
            debug_assert_eq!(gamma2, (Q - 1) / 32);
            encode_hinted_high_bits::<{ (Q - 1) / 32 }, false>(
                output,
                hint_codes::<{ (Q - 1) / 32 }>(az),
                hints,
            );
        }
    }
}

/// Encode HighBits and the direction used by UseHint in a signed byte.
/// Let γ = γ₂, q = 2mγ + 1, and r = x mod q. For x in (−q, q), the
/// approximation error in coefficient units is less than one. It moves
/// the value toward zero, so only negative multiples of γ change floors.
/// Thus h = `floor((-x - [x < 0]) / γ)` ≡ −ceil(r / γ) modulo 2m.
///
/// HighBits is floor(−h/2) mod m, and LowBits is positive exactly when
/// h is odd. Toggling bit zero subtracts one from an odd h or adds one to
/// an even h. After negation and halving, this increments or decrements
/// HighBits respectively, including the wrap at q − 1.
#[inline]
#[cfg(any(
    test,
    not(all(feature = "simd", target_arch = "aarch64", target_feature = "neon"))
))]
fn hint_codes<const GAMMA2: i32>(row: &Poly) -> [i8; N] {
    let reciprocal = const {
        let gamma = GAMMA2 as i64;
        let scale = 1_i64 << 47;
        let remainder = scale % gamma;
        assert!(scale / gamma <= i32::MAX as i64);
        assert!(((Q - 1) as i64) / gamma + 1 < i8::MAX as i64);
        assert!(remainder > 0 && remainder * ((Q - 1) as i64) < scale);
        -(scale / gamma)
    };
    row.coeffs
        .map(|x| ((i64::from(x) * reciprocal) >> 47) as i8)
}

/// FIPS 204 w1Encode after the inverse transform, with the suite's fixed field width.
fn encode_hinted_high_bits<const GAMMA2: i32, const CENTERED: bool>(
    output: &mut [u8],
    mut codes: [i8; N],
    hints: &[u8],
) {
    for &index in hints {
        codes[usize::from(index)] ^= 1;
    }
    if GAMMA2 == (Q - 1) / 88 {
        // Before and after the bit flip, −88 ≤ h ≤ 87. The NEON inverse
        // returns centered codes in [−44,43] so d cannot reach 44.
        let high = codes.map(|h| {
            let d = -h >> 1;
            let t = d + ((d >> 7) & 44);
            if !CENTERED && t == 44 { 0 } else { t as u8 }
        });
        for (dst, &[a, b, c, d]) in output
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .zip(high.as_chunks::<4>().0)
        {
            *dst = [a | b << 6, b >> 2 | c << 4, c >> 4 | d << 2];
        }
    } else {
        for (dst, &[a, b]) in output.iter_mut().zip(codes.as_chunks::<2>().0) {
            *dst = ((-a >> 1) as u8 & 15) | ((-b >> 1) as u8) << 4;
        }
    }
}

fn pack_t0(output: &mut [u8], value: &Poly) {
    pack_poly::<8, 13>(output, value, |coeff| (T0_BOUND - coeff) as u32);
}
fn unpack_t0(input: &[u8]) -> Poly {
    unpack_poly::<8, 13>(input, |value| T0_BOUND - value as i32).0
}
fn pack_eta(output: &mut [u8], eta: i32, value: &Poly) {
    let encode = |coeff| (eta - coeff) as u32;
    if eta == 2 {
        pack_poly::<8, 3>(output, value, encode);
    } else {
        pack_poly::<2, 1>(output, value, encode);
    }
}
fn unpack_eta(input: &[u8], eta: i32) -> (Poly, bool) {
    let decode = |value| eta - value as i32;
    let (poly, maximum) = if eta == 2 {
        unpack_poly::<8, 3>(input, decode)
    } else {
        unpack_poly::<2, 1>(input, decode)
    };
    (poly, maximum <= (2 * eta) as u32)
}
fn pack_z(output: &mut [u8], gamma1: i32, value: &Poly) {
    let encode = |coeff| (gamma1 - coeff) as u32;
    if gamma1 == 1 << 17 {
        pack_poly::<4, 9>(output, value, encode);
    } else {
        pack_poly::<2, 5>(output, value, encode);
    }
}
pub(super) fn pack_w1<const K: usize>(output: &mut [u8], gamma2: i32, value: &PolyVec<K>) {
    let packed_bytes = w1_packed_bytes(gamma2);
    debug_assert_eq!(output.len(), K * packed_bytes);
    for (row, poly) in output.chunks_exact_mut(packed_bytes).zip(&value.polys) {
        if gamma2 == (Q - 1) / 88 {
            pack_poly::<4, 3>(row, poly, |x| x as u32);
        } else {
            pack_poly::<2, 1>(row, poly, |x| x as u32);
        }
    }
}
pub(super) fn pack_pk<const K: usize>(output: &mut [u8], rho: &[u8; 32], t1: &PolyVec<K>) {
    debug_assert_eq!(output.len(), 32 + K * T1_PACKED_BYTES);
    output[..32].copy_from_slice(rho);
    for i in 0..K {
        let offset = 32 + i * T1_PACKED_BYTES;
        pack_t1(&mut output[offset..offset + T1_PACKED_BYTES], &t1.polys[i]);
    }
}
#[allow(clippy::too_many_arguments)]
pub(super) fn pack_sk<const K: usize, const L: usize>(
    output: &mut [u8],
    eta: i32,
    rho: &[u8; 32],
    tr: &[u8; 64],
    key: &[u8; 32],
    t0: &PolyVec<K>,
    s1: &PolyVec<L>,
    s2: &PolyVec<K>,
) {
    const T0_PACKED_BYTES: usize = N * 13 / 8;
    let eta_bytes = eta_packed_bytes(eta);
    let expected = 2 * 32 + 64 + (L + K) * eta_bytes + K * T0_PACKED_BYTES;
    debug_assert_eq!(output.len(), expected);
    output[..32].copy_from_slice(rho);
    output[32..64].copy_from_slice(key);
    output[64..128].copy_from_slice(tr);
    let mut offset = 128;
    for poly in &s1.polys {
        pack_eta(&mut output[offset..offset + eta_bytes], eta, poly);
        offset += eta_bytes;
    }
    for poly in &s2.polys {
        pack_eta(&mut output[offset..offset + eta_bytes], eta, poly);
        offset += eta_bytes;
    }
    for poly in &t0.polys {
        pack_t0(&mut output[offset..offset + T0_PACKED_BYTES], poly);
        offset += T0_PACKED_BYTES;
    }
    debug_assert_eq!(offset, output.len());
}
#[allow(clippy::too_many_arguments)]
pub(super) fn unpack_sk<const K: usize, const L: usize>(
    input: &[u8],
    eta: i32,
    rho: &mut [u8; 32],
    tr: &mut [u8; 64],
    key: &mut [u8; 32],
    t0: &mut PolyVec<K>,
    s1: &mut PolyVec<L>,
    s2: &mut PolyVec<K>,
) -> bool {
    const T0_PACKED_BYTES: usize = N * 13 / 8;
    let eta_bytes = eta_packed_bytes(eta);
    let expected = 2 * 32 + 64 + (L + K) * eta_bytes + K * T0_PACKED_BYTES;
    debug_assert_eq!(input.len(), expected);
    rho.copy_from_slice(&input[..32]);
    key.copy_from_slice(&input[32..64]);
    tr.copy_from_slice(&input[64..128]);
    let mut offset = 128;
    let mut canonical = true;
    for poly in &mut s1.polys {
        let (decoded, valid) = unpack_eta(&input[offset..offset + eta_bytes], eta);
        *poly = decoded;
        canonical &= valid;
        offset += eta_bytes;
    }
    for poly in &mut s2.polys {
        let (decoded, valid) = unpack_eta(&input[offset..offset + eta_bytes], eta);
        *poly = decoded;
        canonical &= valid;
        offset += eta_bytes;
    }
    for poly in &mut t0.polys {
        *poly = unpack_t0(&input[offset..offset + T0_PACKED_BYTES]);
        offset += T0_PACKED_BYTES;
    }
    debug_assert_eq!(offset, input.len());
    canonical
}
pub(super) fn pack_sig_response<const L: usize>(
    output: &mut [u8],
    c_tilde: &[u8],
    gamma1: i32,
    z: &PolyVec<L>,
) {
    let z_bytes = z_packed_bytes(gamma1);
    debug_assert_eq!(output.len(), c_tilde.len() + L * z_bytes);
    let (commitment, response) = output.split_at_mut(c_tilde.len());
    commitment.copy_from_slice(c_tilde);
    for (encoded, poly) in response.chunks_exact_mut(z_bytes).zip(&z.polys) {
        pack_z(encoded, gamma1, poly);
    }
}
/// Write an accepted hint directly in its FIPS 204 sparse encoding.
pub(super) fn pack_hint<const K: usize>(
    output: &mut [u8],
    gamma2: i32,
    low: &PolyVec<K>,
    high: &PolyVec<K>,
) {
    let (indices, row_ends) = output.split_at_mut(output.len() - K);
    let mut count = 0;
    for ((low, high), end) in low.polys.iter().zip(&high.polys).zip(row_ends) {
        for (i, (&lo, &hi)) in low.coeffs.iter().zip(&high.coeffs).enumerate() {
            if make_hint(gamma2, lo, hi) {
                indices[count] = i as u8;
                count += 1;
            }
        }
        *end = count as u8;
    }
    indices[count..].fill(0);
}
#[cfg(test)]
mod tests {
    use super::*;

    // Serial reference independent of the whole-byte field groups.
    fn unpack_bitstream(input: &[u8], bits: usize, decode: impl Fn(u32) -> i32) -> (Poly, u32) {
        debug_assert_eq!(input.len(), N * bits / 8);
        let mask = (1_u64 << bits) - 1;
        let mut accumulator = 0_u64;
        let mut accumulator_bits = 0;
        let mut input_index = 0;
        let mut maximum = 0;
        let mut poly = Poly::default();
        for coeff in &mut poly.coeffs {
            while accumulator_bits < bits {
                accumulator |= u64::from(input[input_index]) << accumulator_bits;
                input_index += 1;
                accumulator_bits += 8;
            }
            let encoded = (accumulator & mask) as u32;
            maximum = maximum.max(encoded);
            *coeff = decode(encoded);
            accumulator >>= bits;
            accumulator_bits -= bits;
        }
        (poly, maximum)
    }

    #[test]
    fn challenge_refills_keep_signs_and_rejection_order() {
        struct Reader<'a>(&'a mut usize);
        impl XofReader for Reader<'_> {
            fn read(&mut self, block: &mut [u8]) {
                assert_eq!(block.len(), 136);
                block.fill(255);
                match *self.0 {
                    0 => {
                        block[..8].fill(0xa5);
                        block[135] = 0;
                    }
                    1 => {}
                    2 => {
                        for (i, byte) in block.iter_mut().enumerate() {
                            *byte = (i + 1) as u8;
                        }
                    }
                    _ => panic!("unexpected fourth squeeze"),
                }
                *self.0 += 1;
            }
        }
        for tau in [39, 49, 60] {
            let mut reads = 0;
            let mut reader = Reader(&mut reads);
            let result = challenge_from_blocks(tau, |block| reader.read(block));
            assert_eq!(reads, 3);
            for (i, &coeff) in result.coeffs.iter().enumerate() {
                let expected = if i < tau {
                    1 - 2 * ((0xa5 >> (i % 8)) & 1)
                } else {
                    0
                };
                assert_eq!(coeff, expected);
            }
        }
    }

    #[test]
    fn challenge_rotation_keeps_each_sign_across_rejected_draws() {
        for tau in [0, 1, 39, 49, 60, 64] {
            let signs = 0xe2ac_5853_e857_3139_u64;
            let result = challenge_from_blocks(tau, |block| {
                block[..8].copy_from_slice(&signs.to_le_bytes());
                for (j, pair) in block[8..].as_chunks_mut::<2>().0.iter_mut().enumerate() {
                    let index = (N - tau + j) as u8;
                    // Reject once unless i is the final index, where every byte is legal.
                    *pair = [u8::MAX, index];
                }
            });
            for (i, &value) in result.coeffs.iter().enumerate() {
                let expected = if i < N - tau {
                    0
                } else {
                    1 - 2 * ((signs >> (i - (N - tau))) & 1) as i32
                };
                assert_eq!(value, expected);
            }
        }
    }

    #[test]
    fn challenge_matches_bytewise_shake_for_all_parameter_sets() {
        for (tau, seed_len) in [(39, 32), (49, 48), (60, 64)] {
            let seed: Vec<_> = (0..seed_len).map(|i| (i * 11 + 5) as u8).collect();
            let mut sponge = Shake256::default();
            sponge.update(&seed);
            let mut reader = sponge.finalize_xof();
            let mut sign_bits = [0; 8];
            reader.read(&mut sign_bits);
            let mut expected = [0; N];
            for (j, i) in (N - tau..N).enumerate() {
                let selected = loop {
                    let mut byte = [0];
                    reader.read(&mut byte);
                    if usize::from(byte[0]) <= i {
                        break usize::from(byte[0]);
                    }
                };
                expected[i] = expected[selected];
                expected[selected] = 1 - 2 * i32::from((sign_bits[j / 8] >> (j % 8)) & 1);
            }
            assert_eq!(poly_challenge(tau, &seed).coeffs, expected);
        }
    }

    #[test]
    fn uniform_polynomials_match_the_three_byte_shake_sampler() {
        for (row, column) in [(0, 0), (1, 0), (3, 2), (7, 6), (255, 255)] {
            let seed = array::from_fn(|i| (i as u8).wrapping_mul(31));
            let mut actual = [0; N];
            let nonce = ((row as u16) << 8) | column as u16;
            poly_uniform_into(&matrix_prefix(&seed), nonce, &mut actual);
            assert_eq!(actual, matrix_entry(&seed, row, column).coeffs);
        }
    }

    #[test]
    fn compaction_preserves_order_across_overlapping_groups() {
        for mask in 0..256 {
            let mut groups = [
                array::from_fn(|i| {
                    if mask & (1 << i) == 0 {
                        Q - 1 - i as i32
                    } else {
                        Q
                    }
                }),
                array::from_fn(|i| i as i32),
                array::from_fn(|i| {
                    if mask & (1 << i) == 0 {
                        0x7f_ffff
                    } else {
                        8 + i as i32
                    }
                }),
            ];
            let expected: Vec<_> = groups
                .as_flattened()
                .iter()
                .copied()
                .filter(|&x| x < Q)
                .collect();
            let count = compact_uniform(&mut groups);
            assert_eq!(&groups.as_flattened()[..count], expected, "mask {mask}");
        }
        assert_eq!(compact_uniform(&mut [[Q; 8]; 7]), 0);
    }

    #[test]
    fn rate_decoder_preserves_order_at_q_and_stops_at_requested_length() {
        let raw: [u32; 56] = core::array::from_fn(|i| match i % 9 {
            0 => Q as u32,
            1 => Q as u32 - 1,
            4 => 0xff_ffff,
            5 => 0x80_0000 | i as u32,
            _ => (i as u32 * 0x185ab) & 0x7f_ffff,
        });
        let mut bytes = [0; 168];
        for (dst, value) in bytes.chunks_exact_mut(3).zip(raw) {
            dst.copy_from_slice(&value.to_le_bytes()[..3]);
        }
        let reference: Vec<_> = raw
            .iter()
            .map(|&v| (v & 0x7f_ffff) as i32)
            .filter(|v| *v < Q)
            .collect();
        let mut state = [0; 25];
        for (word, bytes) in state.iter_mut().zip(bytes.as_chunks::<8>().0) {
            *word = u64::from_le_bytes(*bytes);
        }
        for len in 0..=57 {
            let mut out = [-1; 57];
            let words = state[..RATE_WORDS].as_chunks::<3>().0;
            let used = read_uniform_coefficients(words.iter().copied(), &mut out[..len]);
            assert_eq!(used, reference.len().min(len));
            assert_eq!(out[..used], reference[..used]);
            assert!(out[used..].iter().all(|&v| v == -1));
            let mut scratch = [-1; 57];
            assert_eq!(read_uniform_rate(&state, &mut scratch[..len]), used);
            assert_eq!(&scratch[..used], &reference[..used]);
        }
    }

    #[test]
    fn whole_rate_acceptance_preserves_every_partial_tail_and_rejection_position() {
        for rejected in 0..=56 {
            let mut bytes = [0; 168];
            let mut expected = Vec::new();
            for (i, dst) in bytes.chunks_exact_mut(3).enumerate() {
                let value = if i == rejected { Q } else { Q - 1 - i as i32 };
                dst.copy_from_slice(&(value | 0x80_0000).to_le_bytes()[..3]);
                if value < Q {
                    expected.push(value);
                }
            }
            let mut state = [0; 25];
            for (word, bytes) in state.iter_mut().zip(bytes.as_chunks::<8>().0) {
                *word = u64::from_le_bytes(*bytes);
            }
            for len in 0..=57 {
                let mut out = [-1; 57];
                let used = read_uniform_rate(&state, &mut out[..len]);
                assert_eq!(used, expected.len().min(len));
                assert_eq!(out[..used], expected[..used]);
                assert!(out[len..].iter().all(|&v| v == -1));
            }
        }
    }
    #[test]
    fn streamed_and_cached_matrix_products_match_termwise_montgomery_reduction() {
        fn check<const K: usize, const L: usize>() {
            let rho = [0xa6; 32];
            let matrix = matrix_expand::<K, L>(&rho);
            for (row, entries) in matrix.iter().enumerate() {
                for (column, poly) in entries.polys.iter().enumerate() {
                    assert_eq!(poly.coeffs, matrix_entry(&rho, row, column).coeffs);
                }
            }
            let input = PolyVec {
                polys: array::from_fn(|column| Poly {
                    coeffs: array::from_fn(|i| match i % 4 {
                        0 => i32::MIN,
                        1 => i32::MAX,
                        2 => 0,
                        _ => (15 * column as i32 - i as i32) * Q,
                    }),
                }),
            };
            let streamed = matrix_pointwise_from_seed::<K, L>(&rho, &input);
            let mut cached = PolyVec::default();
            matrix_pointwise(&matrix, &input, &mut cached);
            assert!(streamed == cached);
            #[cfg(all(feature = "simd", target_arch = "aarch64"))]
            {
                let key: Vec<u8> = (0..32 + K * T1_PACKED_BYTES)
                    .map(|i| (i * 53 + 7) as u8)
                    .collect();
                let mut tr = [0; 64];
                super::super::backend::shake256_into(&mut tr, &[&key]);
                let row_bytes = if K == 4 { 192 } else { 128 };
                let packed: Vec<u8> = (0..K * row_bytes).map(|i| (i * 7) as u8).collect();
                let context = b"bench";
                for message_len in [0, 65, 128, 512, 4096, 32_768, 65_536] {
                    let message = vec![0x39; message_len];
                    let mut mu = [0; 64];
                    super::super::backend::shake256_into(
                        &mut mu,
                        &[&tr, &[0, 5], context, &message],
                    );
                    let mut expected = [0; 64];
                    super::super::backend::shake256_into(&mut expected, &[&mu, &packed]);

                    let mut packed_rows = 0;
                    let seed = [0xa3; 64];
                    let seed = &seed[..K * 8];
                    let (key_hash, challenge) = matrix_pair::start_key_hash(
                        &key,
                        seed,
                        60,
                        (K == 8 && context.len() + message_len < 70).then_some(&rho),
                    );
                    assert_eq!(challenge.coeffs, poly_challenge(60, seed).coeffs);
                    let actual = matrix_pair::commitment::<K, L>(
                        &rho,
                        key_hash,
                        row_bytes,
                        context,
                        &message,
                        |_| false,
                        |i, row, out| {
                            assert_eq!(i, packed_rows);
                            packed_rows += 1;
                            for (entry, poly) in row.iter().zip(&matrix[i].polys) {
                                assert_eq!(entry, &poly.coeffs);
                            }
                            out.copy_from_slice(&packed[i * row_bytes..(i + 1) * row_bytes]);
                        },
                    );
                    assert_eq!(packed_rows, K);
                    assert_eq!(actual, expected);
                }
            }
            for (row, row_product) in matrix.iter().zip(&cached.polys) {
                for i in 0..N {
                    let expected: i64 = row
                        .polys
                        .iter()
                        .zip(&input.polys)
                        .map(|(a, b)| {
                            i64::from(montgomery_reduce(
                                i64::from(a.coeffs[i]) * i64::from(b.coeffs[i]),
                            ))
                        })
                        .sum();
                    assert_eq!(
                        i64::from(row_product.coeffs[i].rem_euclid(Q)),
                        expected.rem_euclid(i64::from(Q))
                    );
                }
            }
        }
        check::<4, 4>();
        check::<6, 5>();
        check::<8, 7>();
    }
    #[test]
    fn bit_packing_is_little_endian_and_roundtrips() {
        let poly = Poly {
            coeffs: array::from_fn(|i| (i % 1024) as i32),
        };
        let mut encoded = [0_u8; N * 10 / 8];
        pack_t1(&mut encoded, &poly);
        assert_eq!(&encoded[..5], &[0, 4, 32, 192, 0]);
        let (decoded, maximum) = unpack_bitstream(&encoded, 10, |value| value as i32);
        assert!(decoded == poly);
        assert_eq!(maximum, 255);
        assert_eq!(
            unpack_t1_shifted(&encoded).coeffs,
            poly.coeffs.map(|c| c << D)
        );
        let ones = [0xff; T1_PACKED_BYTES];
        assert_eq!(unpack_t1_shifted(&ones).coeffs, [1023 << D; N]);
    }
    #[test]
    fn secret_fields_match_bitstream_and_reject_invalid_eta_at_every_position() {
        for (bits, eta) in [(3, 2), (4, 4), (13, 0)] {
            let mut input = vec![0; N * bits / 8];
            for phase in 0..8 * bits {
                input.fill(0);
                for (i, chunk) in input.chunks_exact_mut(bits).enumerate() {
                    let bit = (phase + i) % (8 * bits);
                    chunk[bit / 8] = 1 << (bit % 8);
                }
                let offset = if bits == 13 { T0_BOUND } else { eta };
                let (reference, maximum) = unpack_bitstream(&input, bits, |v| offset - v as i32);
                let mut encoded = vec![0xff; input.len()];
                if bits == 13 {
                    assert_eq!(unpack_t0(&input).coeffs, reference.coeffs);
                    pack_t0(&mut encoded, &reference);
                } else {
                    let (actual, valid) = unpack_eta(&input, eta);
                    assert!(valid && maximum <= (2 * eta) as u32);
                    assert_eq!(actual.coeffs, reference.coeffs);
                    pack_eta(&mut encoded, eta, &reference);
                }
                assert_eq!(encoded, input);
            }
            if eta != 0 {
                // Set exactly one unused code, including the final field of a polynomial.
                for i in 0..N {
                    input.fill(0);
                    for bit in i * bits..(i + 1) * bits {
                        input[bit / 8] |= 1 << (bit % 8);
                    }
                    assert!(!unpack_eta(&input, eta).1);
                }
            }
        }
    }
    #[test]
    fn verification_decoders_match_bitstream_at_every_field_boundary() {
        for (bits, gamma1, group_bytes) in [(10, 0, 5), (18, 1 << 17, 9), (20, 1 << 19, 5)] {
            let compare = |input: &[u8]| {
                let expected = unpack_bitstream(input, bits, |v| {
                    if bits == 10 {
                        (v << D) as i32
                    } else {
                        gamma1 - v as i32
                    }
                })
                .0;
                let actual = if bits == 10 {
                    unpack_t1_shifted(input)
                } else {
                    unpack_z(input, gamma1)
                };
                assert_eq!(actual.coeffs, expected.coeffs, "{bits}-bit encoding");
                if bits != 10 {
                    let mut encoded = vec![0xff; input.len()];
                    pack_z(&mut encoded, gamma1, &actual);
                    assert_eq!(encoded, input);
                }
            };
            let mut input = vec![0; N * bits / 8];
            for fill in [0, 0xff, 0x55, 0xaa] {
                input.fill(fill);
                compare(&input);
            }
            // Walk each bit of each group, offsetting adjacent groups to detect reordering.
            for phase in 0..8 * group_bytes {
                input.fill(0);
                for (index, group) in input.chunks_exact_mut(group_bytes).enumerate() {
                    let bit = (phase + index) % (8 * group_bytes);
                    group[bit / 8] = 1 << (bit % 8);
                }
                compare(&input);
            }
        }
    }
    #[test]
    fn ntt_of_x_matches_the_bit_reversed_odd_powers() {
        // Independent of the butterfly order and Montgomery representation.
        let mut x = Poly::default();
        x.coeffs[1] = 1;
        ntt(&mut x);
        let mut odd_power = 1753_i64;
        for i in 0..N {
            let j = usize::from((i as u8).reverse_bits());
            assert_eq!(x.coeffs[j].rem_euclid(Q), odd_power as i32);
            odd_power = odd_power * 1753 * 1753 % i64::from(Q);
            assert!(ZETAS[i].abs() < Q && ZETAS[i] & 1 == 0);
        }
    }

    #[test]
    fn norm_checks_every_position_and_handles_signed_extremes() {
        let mut value = PolyVec::<2>::default();
        assert!(vec_chknorm(&value, 0));
        assert!(vec_chknorm(&value, (Q - 1) / 8 + 1));
        for position in 0..2 * N {
            let (row, column) = (position / N, position % N);
            for x in [i32::MIN, -25, -24, 0, 24, 25, i32::MAX] {
                value.polys[row].coeffs[column] = x;
                assert_eq!(vec_chknorm(&value, 25), x.unsigned_abs() >= 25);
            }
            value.polys[row].coeffs[column] = 0;
        }
    }

    #[test]
    fn sparse_products_are_centered_without_an_extra_reduction() {
        for (tau, eta, gamma2) in [
            (39, 2, (Q - 1) / 88),
            (49, 4, (Q - 1) / 32),
            (60, 2, (Q - 1) / 32),
        ] {
            // A consecutive run of signed units reaches both extremes of
            // the negacyclic convolution when multiplied by a constant.
            let mut challenge = Poly::default();
            challenge.coeffs[1..=tau].fill(1);
            ntt(&mut challenge);
            for scale in [eta, -eta, T0_BOUND, 1 - T0_BOUND] {
                let mut secret = Poly { coeffs: [scale; N] };
                ntt(&mut secret);
                let mut value = PolyVec::default();
                challenge_products(&mut value, &challenge, &PolyVec { polys: [secret] });
                let product = &value.polys[0];
                for (i, &x) in product.coeffs.iter().enumerate() {
                    // Each term that wraps past X^256 changes sign.
                    assert_eq!(x, (2 * i.min(tau) as i32 - tau as i32) * scale);
                }
                assert_eq!(
                    vec_chknorm(&value, gamma2),
                    tau as i32 * scale.abs() >= gamma2
                );
            }
        }
    }

    #[test]
    fn signing_vector_arithmetic_and_high_bits_match_the_bitstream() {
        for (gamma2, bits) in [((Q - 1) / 88, 6), ((Q - 1) / 32, 4)] {
            let modulus = (Q - 1) / (2 * gamma2);
            let high = PolyVec::<2> {
                polys: array::from_fn(|row| Poly {
                    coeffs: array::from_fn(|i| (row * N + i) as i32 % modulus),
                }),
            };
            let mut adjusted = PolyVec::default();
            vec_sub(&mut adjusted, &high);
            assert!(vec_chknorm(&adjusted, modulus - 1));
            assert!(!vec_chknorm(&adjusted, modulus));
            vec_add(&mut adjusted, &high);
            assert!(!vec_chknorm(&adjusted, 1));
            adjusted.polys[1].coeffs[N - 1] = i32::MIN;
            assert!(vec_chknorm(&adjusted, modulus));
            let mut packed = vec![0; 2 * w1_packed_bytes(gamma2)];
            pack_w1(&mut packed, gamma2, &high);
            for (row, encoded) in high
                .polys
                .iter()
                .zip(packed.chunks_exact(w1_packed_bytes(gamma2)))
            {
                let (reference, _) = unpack_bitstream(encoded, bits, |x| x as i32);
                assert_eq!(reference.coeffs, row.coeffs);
            }
        }
    }

    #[test]
    fn transforms_match_scalar_butterflies_coefficient_for_coefficient() {
        for inverse in [false, true] {
            for seed in [0_u32, 1, 0x8549_ad11] {
                let mut rng = seed;
                let coefficients = array::from_fn(|i| {
                    rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    match i % 7 {
                        0 => Q / 2,
                        1 => -Q / 2,
                        _ => (rng % Q as u32) as i32 - Q / 2,
                    }
                });
                let mut poly = Poly {
                    coeffs: coefficients,
                };
                let mut reference = poly.clone();
                if inverse {
                    ntt_scalar::invntt_tomont(&mut reference);
                    invntt_tomont(&mut poly);
                } else {
                    ntt_scalar::ntt(&mut reference);
                    ntt(&mut poly);
                }
                assert_eq!(poly.coeffs, reference.coeffs);
            }
        }
    }
    #[test]
    fn verification_ntt_matches_permuted_fips_frequencies() {
        let mut input = Poly {
            coeffs: array::from_fn(|i| (i as i32).pow(2) - 1_234),
        };
        let mut reference = input.clone();
        ntt_scalar::ntt(&mut reference);
        verification_ntt(&mut input);
        verification_order(&mut input);
        assert_eq!(input.coeffs, reference.coeffs);
    }

    #[test]
    fn public_vector_scale_minimizes_the_four_point_bound() {
        let norm = |s| scaled_roots(s).map(i32::abs).into_iter().sum::<i32>();
        // Negation preserves the norm. For any larger positive centered
        // multiplier, the first coordinate already exceeds this bound.
        let best = (norm(T1_ROOTS[0]), T1_ROOTS[0]);
        assert_eq!(best, (282_547, 6109));
        for s in 1..=best.0 {
            assert!((norm(s), s) >= best);
        }
    }

    #[test]
    fn scaled_transforms_match_the_shifted_product_on_every_basis_vector() {
        let q = i64::from(Q);
        for index in 0..N {
            let mut t1 = Poly::default();
            t1.coeffs[index] = 1023;
            let mut packed = [0; T1_PACKED_BYTES];
            pack_t1(&mut packed, &t1);
            let mut c = Poly::default();
            c.coeffs[N - 1 - index] = if index.is_multiple_of(2) { 1 } else { -1 };
            let mut expected_c = c.clone();
            let mut expected_t = t1.clone();
            expected_t.coeffs[index] <<= D;
            ntt_scalar::ntt(&mut expected_t);
            ntt_scalar::ntt(&mut expected_c);
            verification_t1(&packed, &mut t1);
            verification_challenge(&mut c);
            verification_order(&mut t1);
            verification_order(&mut c);
            for i in 0..N {
                let t = i64::from(t1.coeffs[i]);
                let v = i64::from(c.coeffs[i]);
                let reference = i64::from(expected_t.coeffs[i]) * i64::from(expected_c.coeffs[i]);
                assert_eq!(
                    (v - i64::from(expected_c.coeffs[i]) * i64::from(CHALLENGE_ROOTS[0])) % q,
                    0
                );
                assert_eq!((t * v - reference) % q, 0);
            }
        }
    }

    #[test]
    fn fused_verification_inverse_matches_separate_scale_modulo_q() {
        const BOUND: i32 = 7_374_362;
        let mut rng = 0x81fe_1753_u32;
        for case in 0..20 {
            let mut reference = Poly {
                coeffs: array::from_fn(|i| match case {
                    0 => BOUND,
                    1 => -BOUND,
                    2 | 3 => {
                        if (i < N / 2) == (case == 2) {
                            BOUND
                        } else {
                            -BOUND
                        }
                    }
                    _ => {
                        rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        (rng % (2 * BOUND + 1) as u32) as i32 - BOUND
                    }
                }),
            };
            let mut actual = reference.clone();
            let mut scalar = reference.clone();
            ntt_scalar::invntt_tomont(&mut reference);
            ntt_scalar::invntt_for_verification(&mut scalar);
            verification_order(&mut actual);
            invntt_for_verification(&mut actual);
            assert_eq!(actual.coeffs, scalar.coeffs);
            for (&got, &want) in actual.coeffs.iter().zip(&reference.coeffs) {
                assert!(got.abs() < Q);
                assert_eq!(got.rem_euclid(Q), want.rem_euclid(Q));
            }
        }
    }

    #[test]
    fn all_butterflies_fit_i32_and_signing_products_need_no_extra_reduction() {
        let q = i64::from(Q);
        let zeta = ZETAS.iter().map(|v| i64::from(v.abs())).max().unwrap();
        // |(a - t*q)/2^32| where the Montgomery correction t is a signed i32.
        let mont_bound = |abs_a: i64| (abs_a + (1_i64 << 31) * q) >> 32;
        let forward_bound = |mut bound: i64| {
            for _ in 0..N.ilog2() {
                bound += mont_bound(zeta * bound);
            }
            bound
        };
        let inverse_bound = |mut bound: i64, scale: i32| {
            for _ in 0..N.ilog2() {
                let sum_or_difference = 2 * bound;
                assert!(sum_or_difference <= i64::from(i32::MAX));
                bound = sum_or_difference.max(mont_bound(zeta * sum_or_difference));
            }
            mont_bound(i64::from(scale.abs()) * bound)
        };
        let z = forward_bound(1 << 19);
        let c = forward_bound(1);
        // The scaled transforms use direct four-term sums for two
        // levels and six ordinary Montgomery butterflies thereafter.
        let scaled_bound = |roots: [i32; 4], input: i64| {
            let mut bound = roots.map(i64::from).into_iter().map(i64::abs).sum::<i64>() * input;
            for _ in 2..N.ilog2() {
                bound += mont_bound(q * bound);
            }
            assert!(i32::try_from(bound).is_ok());
            bound
        };
        let scaled_c = scaled_bound(CHALLENGE_ROOTS, 1);
        let t1 = scaled_bound(T1_ROOTS, 1023);
        assert_eq!((scaled_c, t1), (36_714_698, 317_710_285));
        assert!(i32::try_from(z.max(c)).is_ok());
        // Include the signed low-word correction in the 64-bit bound.
        let difference = 7 * (q - 1) * z + scaled_c * t1;
        assert!(difference <= i64::MAX - (1_i64 << 31) * q);
        let fused = mont_bound(difference);
        assert!(fused <= 7_374_362);
        assert!(
            inverse_bound(fused, INVERSE_SCALE) < q && inverse_bound(fused, VERIFICATION_ROOT) < q,
            "signed high-bit input must lie in (-q, q)"
        );

        // In key generation and signing the input to A is s1 or y. Both
        // fit the z bound. Key generation adds s2 before the same caddq.
        let dot = mont_bound(7 * (q - 1) * z);
        assert!(inverse_bound(dot, INVERSE_SCALE) + 4 < q);

        // c has at most 60 nonzeros of magnitude one. This bound on the
        // actual convolution excludes an INTT output shifted by ±q.
        let t0 = i64::from(T0_BOUND);
        let product = mont_bound(c * forward_bound(t0));
        assert!(inverse_bound(product, INVERSE_SCALE) + 60 * t0 < q);
        // Adding y or subtracting from LowBits cannot reach reduce32's
        // first rounding threshold, even at the largest suite parameters.
        let max_beta = 60 * 4;
        for bound in [1_i64 << 19, (q - 1) / 32] {
            assert!(bound + max_beta < 1 << 22);
        }
        assert!(60 * t0 < (q - 1) / 32);
        assert!(39 * t0 >= (q - 1) / 88);
    }
    #[test]
    fn fused_verification_product_matches_separate_montgomery_products() {
        // Include both signs at the conservative forward-transform bounds.
        let alternating = |i: usize, bound: i32| [bound, -bound, 0, 1, -1][i % 5];
        let challenge = Poly {
            coeffs: array::from_fn(|i| alternating(i, 36_714_698)),
        };
        let t1 = Poly {
            coeffs: array::from_fn(|i| alternating(i / 5, 317_710_285)),
        };
        // Distinct frequencies also check the 4×4 layout in every block.
        let matrix = Poly {
            coeffs: array::from_fn(|i| Q - 1 - i as i32),
        };
        let dot =
            |i: usize| 7 * i64::from(matrix.coeffs[i]) * i64::from(alternating(i / 25, 34_284_016));
        let mut challenge_hat = challenge.clone();
        let mut t1_hat = t1.clone();
        verification_order(&mut challenge_hat);
        verification_order(&mut t1_hat);
        let mut actual = t1_hat.clone();
        verification_product(
            &mut actual,
            VerificationDot::<0>::Streamed(&array::from_fn(dot)),
            &challenge_hat,
            None,
        );
        let mut prepared_matrix = matrix.clone();
        verification_order(&mut prepared_matrix);
        let z = PolyVec::<7> {
            polys: array::from_fn(|_| Poly {
                coeffs: array::from_fn(|i| alternating(i / 25, 34_284_016)),
            }),
        };
        let mut prepared_z = z.clone();
        for poly in &mut prepared_z.polys {
            verification_order(poly);
        }
        let mut resident = Poly::default();
        verification_product(
            &mut resident,
            VerificationDot::Resident([&prepared_matrix.coeffs; 7], &prepared_z),
            &challenge_hat,
            Some(&t1_hat),
        );
        assert_eq!(actual.coeffs, resident.coeffs);
        let mut in_place = t1_hat.clone();
        verification_product(
            &mut in_place,
            VerificationDot::Resident([&matrix.coeffs; 7], &z),
            &challenge_hat,
            None,
        );
        assert_eq!(in_place.coeffs, resident.coeffs);
        verification_order(&mut actual);
        let mut ct = Poly::default();
        poly_pointwise_montgomery(&mut ct, &challenge, &t1);
        for (i, &v) in actual.coeffs.iter().enumerate() {
            assert!(v.abs() <= 7_374_362);
            let raw = dot(i) - i64::from(challenge.coeffs[i]) * i64::from(t1.coeffs[i]);
            assert_eq!(v, montgomery_reduce(raw));
            let expected = montgomery_reduce(dot(i)) - ct.coeffs[i];
            assert_eq!(v.rem_euclid(Q), expected.rem_euclid(Q));
        }
    }

    #[test]
    fn signed_rounding_matches_fips_for_every_representative_and_hint() {
        fn check<const GAMMA2: i32>() {
            let alpha = 2 * GAMMA2;
            let modulus = (Q - 1) / alpha;
            let all = array::from_fn::<_, N, _>(|i| i as u8);
            let mut buf = [0; 192];
            let output = &mut buf[..w1_packed_bytes(GAMMA2)];
            let bits = output.len() * 8 / N;
            for start in (1 - Q..Q).step_by(N) {
                let row = Poly {
                    coeffs: array::from_fn(|i| (start + i as i32).min(Q - 1)),
                };
                for hints in [&[][..], all.as_slice()] {
                    encode_hinted_high_bits::<GAMMA2, false>(
                        output,
                        hint_codes::<GAMMA2>(&row),
                        hints,
                    );
                    for (i, &x) in row.coeffs.iter().enumerate() {
                        // Independent integer division on canonical residues, including
                        // the (q-1) -> 0 wrap and the positive half at a tie.
                        let residue = x.rem_euclid(Q);
                        let hi = ((residue + GAMMA2 - 1) / alpha) % modulus;
                        let low = (residue - hi * alpha + Q / 2).rem_euclid(Q) - Q / 2;
                        let expected = if hints.is_empty() {
                            hi
                        } else if low > 0 {
                            hi + 1
                        } else {
                            hi - 1
                        };
                        let byte = i * bits / 8;
                        let pair = u16::from_le_bytes([
                            output[byte],
                            output.get(byte + 1).copied().unwrap_or(0),
                        ]);
                        let actual = (pair >> (i * bits % 8)) & ((1 << bits) - 1);
                        assert_eq!(
                            i32::from(actual),
                            expected.rem_euclid(modulus),
                            "x={x}, gamma2={GAMMA2}"
                        );
                    }
                }
            }
        }
        check::<{ (Q - 1) / 88 }>();
        check::<{ (Q - 1) / 32 }>();
    }

    #[test]
    fn verified_high_bits_match_fips_hint_rounding_at_wraps_and_ties() {
        for gamma2 in [(Q - 1) / 88, (Q - 1) / 32] {
            let alpha = 2 * gamma2;
            let modulus = (Q - 1) / alpha;
            let values = [
                0,
                1,
                gamma2,
                gamma2 + 1,
                alpha,
                Q - gamma2 - 1,
                Q - gamma2,
                Q - 1,
            ];
            let values: [i32; N] = array::from_fn(|i| values[(i / 2) % values.len()]);
            // Build the matrix-product representation consumed by INTT-to-Montgomery.
            let mut az = Poly { coeffs: values };
            verification_ntt(&mut az);
            for coefficient in &mut az.coeffs {
                *coefficient = montgomery_reduce(i64::from(*coefficient));
            }
            let hints: Vec<_> = (1..=u8::MAX).step_by(2).collect();
            let mut encoded = vec![0; w1_packed_bytes(gamma2)];
            pack_verified_w1(&mut encoded, &mut az, &hints, gamma2);
            let bits = encoded.len() * 8 / N;
            let (high_bits, _) = unpack_bitstream(&encoded, bits, |v| v as i32);
            for (i, &value) in values.iter().enumerate() {
                // FIPS 204 Decompose chooses the positive half at an exact tie.
                let unwrapped = (value + gamma2 - 1) / alpha;
                let hi = unwrapped % modulus;
                let mut low = value - hi * alpha;
                if low > (Q - 1) / 2 {
                    low -= Q;
                }
                let expected = if i % 2 == 0 {
                    hi
                } else if low > 0 {
                    hi + 1
                } else {
                    hi - 1
                };
                assert_eq!(
                    high_bits.coeffs[i],
                    expected.rem_euclid(modulus),
                    "gamma2={gamma2}, i={i}"
                );
            }
        }
    }
    #[test]
    fn eta_decoding_rejects_unused_encodings() {
        let encoded = [0xff_u8; N * 3 / 8];
        let (_, canonical) = unpack_eta(&encoded, 2);
        assert!(!canonical);
    }
    #[test]
    fn hint_weight_and_packing_cover_rounding_ties_and_the_weight_limit() {
        fn check<const K: usize>(gamma2: i32, omega: usize) {
            let mut low = PolyVec::<K>::default();
            let mut high = PolyVec::<K>::default();
            low.polys[0].coeffs[0] = gamma2;
            low.polys[0].coeffs[1] = -gamma2;
            assert_eq!(hint_weight(gamma2, &low, &high), 0);
            // At the negative tie only a nonzero high coefficient sets the hint.
            high.polys[0].coeffs[1] = 1;
            for i in 2..omega {
                low.polys[0].coeffs[i] = gamma2 + 1;
            }
            low.polys[K - 1].coeffs[255] = -gamma2 - 1;
            assert_eq!(hint_weight(gamma2, &low, &high), omega);
            let mut encoded = vec![0xff; omega + K];
            pack_hint(&mut encoded, gamma2, &low, &high);
            let (indices, ends) = encoded.split_at(omega);
            assert!(indices[..omega - 1].iter().copied().eq(1..omega as u8));
            assert_eq!(indices[omega - 1], 255);
            assert_eq!(&ends[..K - 1], vec![(omega - 1) as u8; K - 1]);
            assert_eq!(ends[K - 1], omega as u8);
            low.polys[K - 1].coeffs[0] = gamma2 + 1;
            assert_eq!(hint_weight(gamma2, &low, &high), omega + 1);
            low.polys[0] = Poly::default();
            pack_hint(&mut encoded, gamma2, &low, &high);
            assert_eq!(&encoded[..2], &[0, 255]);
            assert!(encoded[2..omega + K - 1].iter().all(|&byte| byte == 0));
            assert_eq!(encoded[omega + K - 1], 2);
        }
        check::<4>((Q - 1) / 88, 80);
        check::<6>((Q - 1) / 32, 55);
        check::<8>((Q - 1) / 32, 75);
    }
    #[test]
    fn mask_streams_match_independent_shake256_including_nonce_wrap() {
        fn check<const L: usize>(gamma1: i32) {
            let seed = array::from_fn(|i| (i * 67 + 3) as u8);
            let mut actual = PolyVec::<L>::default();
            for nonce in [0, 1, u16::MAX / L as u16, u16::MAX] {
                vec_uniform_gamma1(&mut actual, gamma1, &seed, nonce);
                for (i, poly) in actual.polys.iter().enumerate() {
                    let index = (usize::from(nonce) * L + i) as u16;
                    let mut bytes = vec![0; z_packed_bytes(gamma1)];
                    shake256_reader(&seed, index).read(&mut bytes);
                    let (reference, _) =
                        unpack_bitstream(&bytes, gamma1_bits(gamma1), |x| gamma1 - x as i32);
                    assert_eq!(poly.coeffs, reference.coeffs);
                }
            }
        }
        check::<4>(1 << 17);
        check::<5>(1 << 19);
        check::<7>(1 << 19);
    }

    #[test]
    fn in_place_decomposition_overwrites_both_vectors_at_rounding_boundaries() {
        let mut high = PolyVec::<2>::default();
        for gamma2 in [(Q - 1) / 88, (Q - 1) / 32] {
            let alpha = 2 * gamma2;
            let modulus = (Q - 1) / alpha;
            let mut low = PolyVec {
                polys: array::from_fn(|row| Poly {
                    coeffs: array::from_fn(|i| {
                        let r = ((i as i32 / 3) * alpha + gamma2 + (i % 3) as i32 - 1) % Q;
                        if row == 0 || r == 0 { r } else { r - Q }
                    }),
                }),
            };
            let input = low.clone();
            vec_decompose(gamma2, &mut low, &mut high);
            for row in 0..2 {
                for i in 0..N {
                    let x = input.polys[row].coeffs[i].rem_euclid(Q);
                    let hi = ((x + gamma2 - 1) / alpha) % modulus;
                    let delta = x - hi * alpha;
                    let lo = if delta > (Q - 1) / 2 {
                        delta - Q
                    } else {
                        delta
                    };
                    assert_eq!(high.polys[row].coeffs[i], hi);
                    assert_eq!(low.polys[row].coeffs[i], lo);
                }
            }
        }
    }

    #[test]
    fn bounded_sampling_preserves_accepted_nibbles_across_refills() {
        for eta in [2, 4] {
            for nonce in [0, 1, 2, u16::MAX] {
                let seed = [nonce as u8; 64];
                let mut reader = shake256_reader(&seed, nonce);
                let mut reference = Vec::new();
                while reference.len() < N {
                    let mut byte = [0];
                    reader.read(&mut byte);
                    for x in [byte[0] & 15, byte[0] >> 4] {
                        match eta {
                            2 if x < 15 => reference.push(2 - i32::from(x % 5)),
                            4 if x < 9 => reference.push(4 - i32::from(x)),
                            _ => {}
                        }
                    }
                }
                assert_eq!(poly_uniform_eta(eta, &seed, nonce).coeffs, reference[..N]);
            }
        }
    }

    #[test]
    fn samplers_obey_parameter_bounds() {
        let seed = [0x5a_u8; 64];
        for eta in [2, 4] {
            let poly = poly_uniform_eta(eta, &seed, 7);
            assert!(
                poly.coeffs
                    .iter()
                    .all(|coefficient| (-eta..=eta).contains(coefficient))
            );
        }
        for gamma1 in [1 << 17, 1 << 19] {
            let mut poly = Poly::default();
            poly_uniform_gamma1(&mut poly, gamma1, &seed, 11);
            let mut bytes = vec![0; z_packed_bytes(gamma1)];
            shake256_reader(&seed, 11).read(&mut bytes);
            let (reference, _) =
                unpack_bitstream(&bytes, gamma1_bits(gamma1), |x| gamma1 - x as i32);
            assert_eq!(poly.coeffs, reference.coeffs);
            assert!(
                poly.coeffs
                    .iter()
                    .all(|coefficient| (-(gamma1 - 1)..=gamma1).contains(coefficient))
            );
        }
    }
}
