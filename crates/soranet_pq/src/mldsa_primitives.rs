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
use core::{array, borrow::Borrow};
use sha3::digest::{ExtendableOutput, Update, XofReader};
use shake::{Shake128, Shake256};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};
#[cfg(all(feature = "simd", target_arch = "aarch64"))]
#[path = "mldsa_matrix_pair.rs"]
pub(super) mod matrix_pair;

#[cfg(all(feature = "simd", target_arch = "aarch64", target_feature = "neon"))]
#[path = "mldsa_ntt_neon.rs"]
mod ntt_neon;
#[cfg(not(all(feature = "simd", target_arch = "aarch64", target_feature = "neon")))]
use self::{scalar_invntt_tomont as invntt_tomont, scalar_ntt as ntt};
#[cfg(all(feature = "simd", target_arch = "aarch64", target_feature = "neon"))]
use ntt_neon::{invntt_tomont, ntt};

const N: usize = 256;
const Q: i32 = 8_380_417;
const D: u32 = 13;
pub(super) const T1_PACKED_BYTES: usize = N * 10 / 8;
const QINV: u64 = 58_728_449;
const ZETAS: [i32; N] = [
    0, 25847, -2608894, -518909, 237124, -777960, -876248, 466468, 1826347, 2353451, -359251,
    -2091905, 3119733, -2884855, 3111497, 2680103, 2725464, 1024112, -1079900, 3585928, -549488,
    -1119584, 2619752, -2108549, -2118186, -3859737, -1399561, -3277672, 1757237, -19422, 4010497,
    280005, 2706023, 95776, 3077325, 3530437, -1661693, -3592148, -2537516, 3915439, -3861115,
    -3043716, 3574422, -2867647, 3539968, -300467, 2348700, -539299, -1699267, -1643818, 3505694,
    -3821735, 3507263, -2140649, -1600420, 3699596, 811944, 531354, 954230, 3881043, 3900724,
    -2556880, 2071892, -2797779, -3930395, -1528703, -3677745, -3041255, -1452451, 3475950,
    2176455, -1585221, -1257611, 1939314, -4083598, -1000202, -3190144, -3157330, -3632928, 126922,
    3412210, -983419, 2147896, 2715295, -2967645, -3693493, -411027, -2477047, -671102, -1228525,
    -22981, -1308169, -381987, 1349076, 1852771, -1430430, -3343383, 264944, 508951, 3097992,
    44288, -1100098, 904516, 3958618, -3724342, -8578, 1653064, -3249728, 2389356, -210977, 759969,
    -1316856, 189548, -3553272, 3159746, -1851402, -2409325, -177440, 1315589, 1341330, 1285669,
    -1584928, -812732, -1439742, -3019102, -3881060, -3628969, 3839961, 2091667, 3407706, 2316500,
    3817976, -3342478, 2244091, -2446433, -3562462, 266997, 2434439, -1235728, 3513181, -3520352,
    -3759364, -1197226, -3193378, 900702, 1859098, 909542, 819034, 495491, -1613174, -43260,
    -522500, -655327, -3122442, 2031748, 3207046, -3556995, -525098, -768622, -3595838, 342297,
    286988, -2437823, 4108315, 3437287, -3342277, 1735879, 203044, 2842341, 2691481, -2590150,
    1265009, 4055324, 1247620, 2486353, 1595974, -3767016, 1250494, 2635921, -3548272, -2994039,
    1869119, 1903435, -1050970, -1333058, 1237275, -3318210, -1430225, -451100, 1312455, 3306115,
    -1962642, -1279661, 1917081, -2546312, -1374803, 1500165, 777191, 2235880, 3406031, -542412,
    -2831860, -1671176, -1846953, -2584293, -3724270, 594136, -3776993, -2013608, 2432395, 2454455,
    -164721, 1957272, 3369112, 185531, -1207385, -3183426, 162844, 1616392, 3014001, 810149,
    1652634, -3694233, -1799107, -3038916, 3523897, 3866901, 269760, 2213111, -975884, 1717735,
    472078, -426683, 1723600, -1803090, 1910376, -1667432, -1104333, -260646, -3833893, -2939036,
    -2235985, -420899, -2286327, 183443, -976891, 1612842, -3545687, -554416, 3919660, -48306,
    -1362209, 3937738, 1400424, -846154, 1976782,
];
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub(super) struct Poly {
    pub(super) coeffs: [i32; N],
}
impl Default for Poly {
    fn default() -> Self {
        Self { coeffs: [0; N] }
    }
}
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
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
fn reduce32(a: i32) -> i32 {
    let t = (a + (1 << 22)) >> 23;
    a - t * Q
}
#[inline]
fn caddq(a: i32) -> i32 {
    a + ((a >> 31) & Q)
}
#[cfg(any(
    test,
    not(all(feature = "simd", target_arch = "aarch64", target_feature = "neon"))
))]
fn scalar_ntt(poly: &mut Poly) {
    let mut k = 0;
    let mut len = 128;
    while len > 0 {
        let mut start = 0;
        while start < N {
            k += 1;
            let zeta = ZETAS[k];
            for j in start..start + len {
                let t = montgomery_reduce(i64::from(zeta) * i64::from(poly.coeffs[j + len]));
                poly.coeffs[j + len] = poly.coeffs[j] - t;
                poly.coeffs[j] += t;
            }
            start += 2 * len;
        }
        len >>= 1;
    }
}
#[cfg(any(
    test,
    not(all(feature = "simd", target_arch = "aarch64", target_feature = "neon"))
))]
fn scalar_invntt_tomont(poly: &mut Poly) {
    const F: i32 = 41_978;
    let mut k = N;
    let mut len = 1;
    while len < N {
        let mut start = 0;
        while start < N {
            k -= 1;
            let zeta = -ZETAS[k];
            for j in start..start + len {
                let t = poly.coeffs[j];
                poly.coeffs[j] = t + poly.coeffs[j + len];
                poly.coeffs[j + len] = t - poly.coeffs[j + len];
                poly.coeffs[j + len] =
                    montgomery_reduce(i64::from(zeta) * i64::from(poly.coeffs[j + len]));
            }
            start += 2 * len;
        }
        len <<= 1;
    }
    for coeff in &mut poly.coeffs {
        *coeff = montgomery_reduce(i64::from(F) * i64::from(*coeff));
    }
}
fn poly_pointwise_montgomery(a: &Poly, b: &Poly) -> Poly {
    Poly {
        coeffs: array::from_fn(|i| {
            montgomery_reduce(i64::from(a.coeffs[i]) * i64::from(b.coeffs[i]))
        }),
    }
}
fn poly_add(a: &Poly, b: &Poly) -> Poly {
    Poly {
        coeffs: array::from_fn(|i| a.coeffs[i] + b.coeffs[i]),
    }
}
fn poly_sub(a: &Poly, b: &Poly) -> Poly {
    Poly {
        coeffs: array::from_fn(|i| a.coeffs[i] - b.coeffs[i]),
    }
}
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
/// Accept RejNTTPoly candidates in stream order, stopping when the polynomial is full.
#[inline]
fn read_uniform_coefficients(block: impl Iterator<Item = [u64; 3]>, out: &mut [i32]) -> usize {
    let mut written = 0;
    for [a, b, c] in block {
        // Eight 24-bit encodings fit in three words. The high bit of each is unused.
        let candidates = [
            a,
            a >> 24,
            (a >> 48) | (b << 16),
            b >> 8,
            b >> 32,
            (b >> 56) | (c << 8),
            c >> 16,
            c >> 40,
        ]
        .map(|word| (word & 0x7f_ffff) as i32);
        if out.len() - written >= 8 && candidates.iter().all(|&value| value < Q) {
            out[written..written + 8].copy_from_slice(&candidates);
            written += 8;
        } else {
            for value in candidates {
                if written == out.len() {
                    return written;
                }
                if value < Q {
                    out[written] = value;
                    written += 1;
                }
            }
        }
    }
    written
}

/// View each 24-byte group of the SHAKE128 rate as three little-endian words.
fn rate_words(block: &[u8; 168]) -> impl Iterator<Item = [u64; 3]> {
    block.as_chunks::<24>().0.iter().map(|chunk| {
        let words = chunk.as_chunks::<8>().0;
        [0, 1, 2].map(|i| u64::from_le_bytes(words[i]))
    })
}

fn poly_uniform(seed: &[u8; 32], nonce: u16) -> Poly {
    let mut reader = shake128_reader(seed, nonce);
    let mut result = Poly::default();
    let mut block = [0_u8; 168];
    let mut count = 0;
    while count < N {
        reader.read(&mut block);
        count += read_uniform_coefficients(rate_words(&block), &mut result.coeffs[count..]);
    }
    result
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
                let candidate = if eta == 2 && nibble < 15 {
                    nibble % 5
                } else if eta == 4 && nibble < 9 {
                    nibble
                } else {
                    continue;
                };
                result.coeffs[count] = eta - i32::from(candidate);
                count += 1;
                if count == N {
                    return result;
                }
            }
        }
    }
}
fn poly_uniform_gamma1(gamma1: i32, seed: &[u8; 64], nonce: u16) -> Poly {
    let bits = gamma1_bits(gamma1);
    let mut buffer = Zeroizing::new([0_u8; N * 20 / 8]);
    let encoded = &mut buffer[..N * bits / 8];
    shake256_reader(seed, nonce).read(encoded);
    unpack_poly(encoded, bits, |value| gamma1 - value as i32).0
}
fn matrix_entry(rho: &[u8; 32], row: usize, column: usize) -> Poly {
    poly_uniform(rho, ((row as u16) << 8) | column as u16)
}
pub(super) fn matrix_expand<const K: usize, const L: usize>(rho: &[u8; 32]) -> [PolyVec<L>; K] {
    array::from_fn(|row| PolyVec {
        polys: array::from_fn(|column| matrix_entry(rho, row, column)),
    })
}
pub(super) fn vec_uniform_eta<const M: usize>(eta: i32, seed: &[u8; 64], nonce: u16) -> PolyVec<M> {
    PolyVec {
        polys: array::from_fn(|i| poly_uniform_eta(eta, seed, nonce.wrapping_add(i as u16))),
    }
}
pub(super) fn vec_uniform_gamma1<const L: usize>(
    gamma1: i32,
    seed: &[u8; 64],
    nonce: u16,
) -> PolyVec<L> {
    PolyVec {
        polys: array::from_fn(|i| {
            poly_uniform_gamma1(
                gamma1,
                seed,
                (L as u16).wrapping_mul(nonce).wrapping_add(i as u16),
            )
        }),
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
pub(super) fn vec_reduce<const M: usize>(value: &mut PolyVec<M>) {
    for poly in &mut value.polys {
        for coeff in &mut poly.coeffs {
            *coeff = reduce32(*coeff);
        }
    }
}
pub(super) fn vec_caddq<const M: usize>(value: &mut PolyVec<M>) {
    for poly in &mut value.polys {
        for coeff in &mut poly.coeffs {
            *coeff = caddq(*coeff);
        }
    }
}
pub(super) fn vec_add<const M: usize>(a: &PolyVec<M>, b: &PolyVec<M>) -> PolyVec<M> {
    PolyVec {
        polys: array::from_fn(|i| poly_add(&a.polys[i], &b.polys[i])),
    }
}
pub(super) fn vec_sub<const M: usize>(a: &PolyVec<M>, b: &PolyVec<M>) -> PolyVec<M> {
    PolyVec {
        polys: array::from_fn(|i| poly_sub(&a.polys[i], &b.polys[i])),
    }
}
pub(super) fn vec_pointwise<const M: usize>(poly: &Poly, value: &PolyVec<M>) -> PolyVec<M> {
    PolyVec {
        polys: array::from_fn(|i| poly_pointwise_montgomery(poly, &value.polys[i])),
    }
}
pub(super) fn matrix_pointwise<const K: usize, const L: usize>(
    matrix: &[PolyVec<L>; K],
    value: &PolyVec<L>,
) -> PolyVec<K> {
    matrix_product(value, |row, column| &matrix[row].polys[column])
}
/// Expand each public matrix entry once and consume it immediately.
pub(super) fn matrix_pointwise_from_seed<const K: usize, const L: usize>(
    rho: &[u8; 32],
    value: &PolyVec<L>,
) -> PolyVec<K> {
    matrix_product(value, |row, column| matrix_entry(rho, row, column))
}
fn matrix_product<const K: usize, const L: usize, Entry: Borrow<Poly>>(
    value: &PolyVec<L>,
    entry: impl Fn(usize, usize) -> Entry,
) -> PolyVec<K> {
    // Montgomery reduction is linear modulo q. Each row has at most seven
    // terms, with |A_ij| < 2^23 and |v_j| <= 2^31. Even after the signed
    // 32-bit Montgomery correction times q, the numerator has magnitude
    // below 2^57; shifting by 32 fits the result in i32.
    const { assert!(L <= 7) };
    PolyVec {
        polys: array::from_fn(|row| {
            let mut products = Zeroizing::new([0_i64; N]);
            for (column, vector_poly) in value.polys.iter().enumerate() {
                let matrix_poly = entry(row, column);
                let coefficients = &matrix_poly.borrow().coeffs;
                for i in 0..N {
                    products[i] += i64::from(coefficients[i]) * i64::from(vector_poly.coeffs[i]);
                }
            }
            Poly {
                coeffs: array::from_fn(|i| montgomery_reduce(products[i])),
            }
        }),
    }
}
pub(super) fn vec_chknorm<const M: usize>(value: &PolyVec<M>, bound: i32) -> bool {
    if bound > (Q - 1) / 8 || bound <= 0 {
        return true;
    }
    value.polys.iter().any(|poly| {
        poly.coeffs
            .iter()
            .any(|coeff| coeff.unsigned_abs() >= bound as u32)
    })
}
pub(super) fn vec_power2round<const M: usize>(value: &PolyVec<M>) -> (PolyVec<M>, PolyVec<M>) {
    let mut high = PolyVec::default();
    let mut low = PolyVec::default();
    for i in 0..M {
        for j in 0..N {
            let high_coeff = (value.polys[i].coeffs[j] + (1 << (D - 1)) - 1) >> D;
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
pub(super) fn vec_decompose<const M: usize>(
    gamma2: i32,
    value: &PolyVec<M>,
) -> (PolyVec<M>, PolyVec<M>) {
    let mut high = PolyVec::default();
    let mut low = PolyVec::default();
    for i in 0..M {
        for j in 0..N {
            (high.polys[i].coeffs[j], low.polys[i].coeffs[j]) =
                decompose(gamma2, value.polys[i].coeffs[j]);
        }
    }
    (high, low)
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
    challenge_from_reader(tau, state.finalize_xof())
}

/// FIPS 204 SampleInBall reads its sign bits once, then consumes rejection
/// samples in stream order, squeezing another SHAKE256 block only as needed.
fn challenge_from_reader(tau: usize, mut reader: impl XofReader) -> Poly {
    let mut block = [0u8; 136];
    reader.read(&mut block);
    let mut signs = u64::from_le_bytes(*block.first_chunk::<8>().expect("SHAKE256 sign bytes"));
    let mut pos = 8;
    let mut result = Poly::default();
    for i in N - tau..N {
        let selected = loop {
            if pos == block.len() {
                reader.read(&mut block);
                pos = 0;
            }
            let index = usize::from(block[pos]);
            pos += 1;
            if index <= i {
                break index;
            }
        };
        result.coeffs[i] = result.coeffs[selected];
        result.coeffs[selected] = 1 - 2 * (signs & 1) as i32;
        signs >>= 1;
    }
    result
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
fn pack_poly(output: &mut [u8], poly: &Poly, bits: usize, encode: impl Fn(i32) -> u32) {
    debug_assert_eq!(output.len(), N * bits / 8);
    output.fill(0);
    let mut accumulator = 0_u64;
    let mut accumulator_bits = 0;
    let mut output_index = 0;
    let mask = (1_u64 << bits) - 1;
    for coeff in poly.coeffs {
        accumulator |= (u64::from(encode(coeff)) & mask) << accumulator_bits;
        accumulator_bits += bits;
        while accumulator_bits >= 8 {
            output[output_index] = accumulator as u8;
            output_index += 1;
            accumulator >>= 8;
            accumulator_bits -= 8;
        }
    }
    debug_assert_eq!(output_index, output.len());
    debug_assert_eq!(accumulator_bits, 0);
}
fn unpack_poly(input: &[u8], bits: usize, decode: impl Fn(u32) -> i32) -> (Poly, u32) {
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
fn pack_t1(output: &mut [u8], value: &Poly) {
    pack_poly(output, value, 10, |coeff| coeff as u32);
}
fn load_le40([a, b, c, d, e]: [u8; 5]) -> u64 {
    u64::from_le_bytes([a, b, c, d, e, 0, 0, 0])
}
/// Decode public t1 directly at its FIPS 204 scale, ready for the NTT.
pub(super) fn unpack_t1_shifted(input: &[u8]) -> Poly {
    assert_eq!(input.len(), T1_PACKED_BYTES);
    let mut poly = Poly::default();
    for (out, &bytes) in poly
        .coeffs
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(input.as_chunks::<5>().0)
    {
        let bits = load_le40(bytes);
        *out = array::from_fn(|i| (((bits >> (10 * i)) & 1023) as i32) << D);
    }
    poly
}
pub(super) fn unpack_z(input: &[u8], gamma1: i32) -> Poly {
    assert_eq!(input.len(), z_packed_bytes(gamma1));
    let mut poly = Poly::default();
    if gamma1 == 1 << 17 {
        const MASK: u64 = (1 << 18) - 1;
        // Four 18-bit fields span nine bytes. The last crosses the 64-bit boundary.
        for (out, &[a, b, c, d, e, f, g, h, i]) in poly
            .coeffs
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(input.as_chunks::<9>().0)
        {
            let bits = u64::from_le_bytes([a, b, c, d, e, f, g, h]);
            *out = [
                gamma1 - (bits & MASK) as i32,
                gamma1 - ((bits >> 18) & MASK) as i32,
                gamma1 - ((bits >> 36) & MASK) as i32,
                gamma1 - ((bits >> 54) as i32 | (i32::from(i) << 10)),
            ];
        }
    } else {
        for (out, &bytes) in poly
            .coeffs
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(input.as_chunks::<5>().0)
        {
            let bits = load_le40(bytes);
            *out = [
                gamma1 - (bits & ((1 << 20) - 1)) as i32,
                gamma1 - (bits >> 20) as i32,
            ];
        }
    }
    poly
}
/// Recover one row of w' and encode its hinted high bits (FIPS 204 Algorithm 8).
pub(super) fn pack_verified_w1(
    output: &mut [u8],
    az: &mut Poly,
    challenge: &Poly,
    t1_hat: &Poly,
    hints: &[u8],
    gamma2: i32,
) {
    for ((az, &c), &t1) in az
        .coeffs
        .iter_mut()
        .zip(&challenge.coeffs)
        .zip(&t1_hat.coeffs)
    {
        // Both products carry the same inverse Montgomery factor. Reduce before INTT.
        *az = reduce32(*az - montgomery_reduce(i64::from(c) * i64::from(t1)));
    }
    invntt_tomont(az);
    if gamma2 == (Q - 1) / 88 {
        encode_hinted_high_bits::<{ (Q - 1) / 88 }>(output, az, hints);
    } else {
        debug_assert_eq!(gamma2, (Q - 1) / 32);
        encode_hinted_high_bits::<{ (Q - 1) / 32 }>(output, az, hints);
    }
}

/// FIPS 204 w1Encode after the inverse transform, with the suite's fixed field width.
fn encode_hinted_high_bits<const GAMMA2: i32>(output: &mut [u8], row: &Poly, hints: &[u8]) {
    let mut high = row.coeffs.map(|r| decompose(GAMMA2, caddq(r)).0 as u8);
    let modulus = (Q - 1) / (2 * GAMMA2);
    for &index in hints {
        let i = usize::from(index);
        let (hi, lo) = decompose(GAMMA2, caddq(row.coeffs[i]));
        high[i] = (if lo > 0 { hi + 1 } else { hi - 1 }).rem_euclid(modulus) as u8;
    }
    if GAMMA2 == (Q - 1) / 88 {
        for (dst, &[a, b, c, d]) in output
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .zip(high.as_chunks::<4>().0)
        {
            *dst = [a | b << 6, b >> 2 | c << 4, c >> 4 | d << 2];
        }
    } else {
        for (dst, &[a, b]) in output.iter_mut().zip(high.as_chunks::<2>().0) {
            *dst = a | b << 4;
        }
    }
}

fn pack_t0(output: &mut [u8], value: &Poly) {
    pack_poly(output, value, 13, |coeff| ((1 << (D - 1)) - coeff) as u32);
}
fn unpack_t0(input: &[u8]) -> Poly {
    unpack_poly(input, 13, |value| (1 << (D - 1)) - value as i32).0
}
fn pack_eta(output: &mut [u8], eta: i32, value: &Poly) {
    pack_poly(output, value, eta_bits(eta), |coeff| (eta - coeff) as u32);
}
fn unpack_eta(input: &[u8], eta: i32) -> (Poly, bool) {
    let (poly, maximum) = unpack_poly(input, eta_bits(eta), |value| eta - value as i32);
    (poly, maximum <= (2 * eta) as u32)
}
fn pack_z(output: &mut [u8], gamma1: i32, value: &Poly) {
    pack_poly(output, value, gamma1_bits(gamma1), |coeff| {
        (gamma1 - coeff) as u32
    });
}
pub(super) fn pack_w1<const K: usize>(output: &mut [u8], gamma2: i32, value: &PolyVec<K>) {
    let packed_bytes = w1_packed_bytes(gamma2);
    let bits = if gamma2 == (Q - 1) / 88 { 6 } else { 4 };
    debug_assert_eq!(output.len(), K * packed_bytes);
    for i in 0..K {
        pack_poly(
            &mut output[i * packed_bytes..(i + 1) * packed_bytes],
            &value.polys[i],
            bits,
            |coeff| coeff as u32,
        );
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
            let result = challenge_from_reader(tau, Reader(&mut reads));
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
        for nonce in [0, 0x0100, 0x0302, 0x0706] {
            let seed = array::from_fn(|i| (i as u8).wrapping_mul(31));
            let mut reader = shake128_reader(&seed, nonce);
            let expected: [i32; N] = array::from_fn(|_| {
                loop {
                    let mut bytes = [0; 3];
                    reader.read(&mut bytes);
                    let value = i32::from_le_bytes([bytes[0], bytes[1], bytes[2] & 0x7f, 0]);
                    if value < Q {
                        break value;
                    }
                }
            });
            assert_eq!(poly_uniform(&seed, nonce).coeffs, expected);
        }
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
        for len in 0..=57 {
            let mut out = [-1; 57];
            let used = read_uniform_coefficients(rate_words(&bytes), &mut out[..len]);
            assert_eq!(used, reference.len().min(len));
            assert_eq!(out[..used], reference[..used]);
            assert!(out[used..].iter().all(|&v| v == -1));
        }
    }
    #[test]
    fn streamed_and_cached_matrix_products_match_termwise_montgomery_reduction() {
        fn check<const K: usize, const L: usize>() {
            let rho = [0xa6; 32];
            let matrix = matrix_expand::<K, L>(&rho);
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
            let cached = matrix_pointwise(&matrix, &input);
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
                let message = [0x39; 128];
                let mut mu = [0; 64];
                super::super::backend::shake256_into(&mut mu, &[&tr, &[0, 5], context, &message]);
                let mut expected = [0; 64];
                super::super::backend::shake256_into(&mut expected, &[&mu, &packed]);
                for scheduled in [false, true] {
                    let mut packed_rows = 0;
                    let actual = matrix_pair::commitment::<K, L>(
                        &rho,
                        &input,
                        &key,
                        row_bytes,
                        |out| {
                            scheduled && matrix_pair::pad_two_block_message(context, &message, out)
                        },
                        |hash| {
                            assert!(!scheduled, "expected the two-block message to be scheduled");
                            assert_eq!(hash, &tr);
                            mu
                        },
                        |i, poly, out| {
                            assert_eq!(i, packed_rows);
                            packed_rows += 1;
                            assert!(poly == &cached.polys[i]);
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
        let (decoded, maximum) = unpack_poly(&encoded, 10, |value| value as i32);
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
    fn verification_decoders_match_bitstream_at_every_field_boundary() {
        for (bits, gamma1, group_bytes) in [(10, 0, 5), (18, 1 << 17, 9), (20, 1 << 19, 5)] {
            let compare = |input: &[u8]| {
                let expected = unpack_poly(input, bits, |v| {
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
                    scalar_invntt_tomont(&mut reference);
                    invntt_tomont(&mut poly);
                } else {
                    scalar_ntt(&mut reference);
                    ntt(&mut poly);
                }
                assert_eq!(poly.coeffs, reference.coeffs);
            }
        }
    }
    #[test]
    fn verification_butterflies_fit_i32_even_for_extreme_public_coefficients() {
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
        let z = forward_bound(1 << 19);
        let c = forward_bound(1);
        let t1 = forward_bound(1023 << D);
        assert!(z.max(c).max(t1) <= i64::from(i32::MAX));
        let difference = mont_bound(7 * (q - 1) * z) + mont_bound(c * t1);
        // reduce32 rounds to multiples of 2^23, then subtracts multiples of q.
        let rounded = (difference + (1 << 22)) >> 23;
        let mut bound = (1 << 22) + rounded * ((1 << 23) - q);
        assert!(difference + (1 << 22) <= i64::from(i32::MAX));
        for _ in 0..N.ilog2() {
            let sum_or_difference = 2 * bound;
            assert!(sum_or_difference <= i64::from(i32::MAX));
            bound = sum_or_difference.max(mont_bound(zeta * sum_or_difference));
        }
        assert!(mont_bound(41_978 * bound) < q, "one caddq must suffice");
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
            ntt(&mut az);
            for coefficient in &mut az.coeffs {
                *coefficient = montgomery_reduce(i64::from(*coefficient));
            }
            let hints: Vec<_> = (1..=u8::MAX).step_by(2).collect();
            let mut encoded = vec![0; w1_packed_bytes(gamma2)];
            pack_verified_w1(
                &mut encoded,
                &mut az,
                &Poly::default(),
                &Poly::default(),
                &hints,
                gamma2,
            );
            let bits = encoded.len() * 8 / N;
            let (high_bits, _) = unpack_poly(&encoded, bits, |v| v as i32);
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
            let poly = poly_uniform_gamma1(gamma1, &seed, 11);
            assert!(
                poly.coeffs
                    .iter()
                    .all(|coefficient| (-(gamma1 - 1)..=gamma1).contains(coefficient))
            );
        }
    }
}
