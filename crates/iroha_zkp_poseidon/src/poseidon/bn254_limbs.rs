//! Four-limb Montgomery arithmetic for the BN254 scalar field on the width-three path.
//!
//! A value is the fully reduced Montgomery residue `aR mod q` with `R = 2^256`.
//! Conversion to and from the field crate goes only through canonical
//! integers, so this module does not depend on that crate's memory layout.
//! General multiplication is the CIOS method without the extra carry word, which is
//! valid because the modulus's top limb is below `(2^64 - 1) / 2 - 1`
//! (Koç et al. 1996; the bound is from the gnark-crypto field generator).
//! The fifth power uses the exact symmetric square and folds the low three
//! words in parallel. The final product folds two words and can share its
//! normalization with the affine layer in the partial rounds.
//! Linear layers reduce once per dot product. Repeated fixed rows use
//! preweighted limbs with a two-word reduction. Other rows accumulate
//! up to four exact products before reducing, since `4q² < qR`. All operations
//! use only integer arithmetic, so every platform computes identical limbs.

use halo2curves::{bn256::Fr, ff::PrimeField};

/// Little-endian limbs of the BN254 scalar-field modulus `q`.
const MODULUS: [u64; 4] = [
    0x43e1_f593_f000_0001,
    0x2833_e848_79b9_7091,
    0xb850_45b6_8181_585d,
    0x3064_4e72_e131_a029,
];
/// `-q^-1 mod 2^64`.
const INV: u64 = 0xc2e1_f593_efff_ffff;
/// `R^2 mod q`, which maps a canonical integer to its Montgomery residue.
const R2: Fe = Fe([
    0x1bb8_e645_ae21_6da7,
    0x53fe_3ab1_e35c_59e3,
    0x8c49_833d_53bb_8085,
    0x0216_d0b1_7f4e_44a5,
]);

/// B⁵ mod q for B = 2⁶⁴, one radix step beyond the Montgomery factor.
const WORD_FACTOR: [u64; 4] = [
    0xb4c6_edf9_7c5f_b586,
    0x708c_8d50_bfeb_93be,
    0x9ffd_1de4_04f7_e0ef,
    0x215b_02ac_9a39_2866,
];

/// A fully reduced BN254 scalar in Montgomery form.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Fe([u64; 4]);

#[inline(always)]
fn mac(acc: u64, a: u64, b: u64, carry: u64) -> (u64, u64) {
    let wide = u128::from(acc) + u128::from(a) * u128::from(b) + u128::from(carry);
    (wide as u64, (wide >> 64) as u64)
}

#[inline(always)]
fn adc(a: u64, b: u64, carry: u64) -> (u64, u64) {
    let wide = u128::from(a) + u128::from(b) + u128::from(carry);
    (wide as u64, (wide >> 64) as u64)
}

/// Subtract `q` once when `value >= q`. The output is canonical for inputs below `2q`.
#[inline(always)]
fn reduce_once(value: [u64; 4]) -> [u64; 4] {
    let (d0, b0) = value[0].overflowing_sub(MODULUS[0]);
    let (d1, b1) = value[1].overflowing_sub(MODULUS[1]);
    let (d1, b1x) = d1.overflowing_sub(u64::from(b0));
    let (d2, b2) = value[2].overflowing_sub(MODULUS[2]);
    let (d2, b2x) = d2.overflowing_sub(u64::from(b1 | b1x));
    let (d3, b3) = value[3].overflowing_sub(MODULUS[3]);
    let (d3, b3x) = d3.overflowing_sub(u64::from(b2 | b2x));
    if b3 | b3x { value } else { [d0, d1, d2, d3] }
}

/// Canonicalize a partial-round sum below 3q. The high limb alone
/// determines the quotient except on a tie with q or 2q.
#[inline(always)]
fn reduce_three(x: [u64; 4]) -> [u64; 4] {
    const {
        assert!(MODULUS[0] < 1 << 63 && MODULUS[1] < 1 << 63);
        assert!(MODULUS[2] >= 1 << 63 && MODULUS[3] < 1 << 62);
    }
    // Doubling this fixed modulus carries only from limb two to three.
    let hi = x[3];
    let twice = 2 * MODULUS[3] + 1;
    if hi == MODULUS[3] || hi == twice {
        return reduce_once(reduce_once(x));
    }
    let n = u64::from(hi > MODULUS[3]) + u64::from(hi > twice);
    let multiple = [
        MODULUS[0] * n,
        MODULUS[1] * n,
        MODULUS[2].wrapping_mul(n),
        MODULUS[3] * n + (n >> 1),
    ];
    let (a, borrow) = x[0].overflowing_sub(multiple[0]);
    let (b, borrow) = x[1].borrowing_sub(multiple[1], borrow);
    let (c, borrow) = x[2].borrowing_sub(multiple[2], borrow);
    let (d, borrow) = x[3].borrowing_sub(multiple[3], borrow);
    debug_assert!(!borrow);
    [a, b, c, d]
}

/// Five-limb row of four independent products followed by one carry chain.
#[inline(always)]
fn mul_word(word: u64, row: [u64; 4]) -> [u64; 5] {
    let [(lo0, hi0), (lo1, hi1), (lo2, hi2), (lo3, hi3)] = row.map(|x| mac(0, word, x, 0));
    let (r1, carry) = lo1.carrying_add(hi0, false);
    let (r2, carry) = lo2.carrying_add(hi1, carry);
    let (r3, carry) = lo3.carrying_add(hi2, carry);
    [lo0, r1, r2, r3, hi3 + u64::from(carry)]
}

/// Exact 512-bit product of two four-limb integers.
#[inline(always)]
fn mul_wide(a: [u64; 4], b: [u64; 4]) -> [u64; 8] {
    let mut product = [0_u64; 8];
    for (i, &a_limb) in a.iter().enumerate() {
        let [lo0, r1, r2, r3, r4] = mul_word(a_limb, b);
        // For B = 2^64 the new row plus the four overlapping limbs
        // is at most (B - 1)(B^4 - 1) + (B^4 - 1) < B^5.
        let (p0, carry) = product[i].carrying_add(lo0, false);
        let (p1, carry) = product[i + 1].carrying_add(r1, carry);
        let (p2, carry) = product[i + 2].carrying_add(r2, carry);
        let (p3, carry) = product[i + 3].carrying_add(r3, carry);
        product[i] = p0;
        product[i + 1] = p1;
        product[i + 2] = p2;
        product[i + 3] = p3;
        product[i + 4] = r4 + u64::from(carry);
    }
    product
}

/// Exact square of a four-limb integer with ten 64 × 64 products.
/// The six off-diagonal products appear twice. At radix B = 2^64, one
/// copy is B·ab + B²·ac + B³·(ad + bc) + B⁴·bd + B⁵·cd. Form it
/// from two rows, double it, then add the four disjoint diagonal squares.
#[inline(always)]
fn square_wide([a, b, c, d]: [u64; 4]) -> [u64; 8] {
    let (ab, abh) = mac(0, a, b, 0);
    let (ac, ach) = mac(0, a, c, 0);
    let (ad, adh) = mac(0, a, d, 0);
    let (bc, bch) = mac(0, b, c, 0);
    let (bd, bdh) = mac(0, b, d, 0);
    let (cd, cdh) = mac(0, c, d, 0);
    // Shifted by two words, ac + B·ad + B²·bd uses four words.
    // Each high half is at most B - 2, leaving room for its carry.
    let (u, carry) = ach.carrying_add(ad, false);
    let (v, carry) = adh.carrying_add(bd, carry);
    let w = bdh + u64::from(carry);
    // The other row has disjoint products ab, bc and cd at odd offsets.
    let (t2, carry) = abh.carrying_add(ac, false);
    let (t3, carry) = bc.carrying_add(u, carry);
    let (t4, carry) = bch.carrying_add(v, carry);
    let (t5, carry) = cd.carrying_add(w, carry);
    let t6 = cdh + u64::from(carry);
    let off = [0, ab, t2, t3, t4, t5, t6, 0];
    let [(a, ah), (b, bh), (c, ch), (d, dh)] = [a, b, c, d].map(|x| mac(0, x, x, 0));
    // Every partial sum is bounded by the exact square, strictly below B^8.
    add_rows(add_rows(off, off), [a, ah, b, bh, c, ch, d, dh])
}

/// Cancel k = N − 4 low limbs, returning (t + m q)/B^k with 0 <= m < B^k.
/// Callers bound this unreduced result below B^4 for B = 2^64.
#[inline(always)]
fn cancel_low<const N: usize>(mut t: [u64; N]) -> [u64; 4] {
    const {
        assert!(N == 5 || N == 6 || N == 8);
    }
    let mut high_carry = 0;
    for i in 0..N - 4 {
        let m = t[i].wrapping_mul(INV);
        // Form the independent products before carrying the sum. The low
        // word of m q is −t[i] mod B, so it carries exactly when t[i] != 0.
        let [_, r1, r2, r3, r4] = mul_word(m, MODULUS);
        let (p1, carry) = t[i + 1].carrying_add(r1, t[i] != 0);
        let (p2, carry) = t[i + 2].carrying_add(r2, carry);
        let (p3, carry) = t[i + 3].carrying_add(r3, carry);
        // r4 < B/4 since m < B and 4q < B^4.
        let (p4, carry) = t[i + 4].carrying_add(r4 + high_carry, carry);
        t[i + 1] = p1;
        t[i + 2] = p2;
        t[i + 3] = p3;
        t[i + 4] = p4;
        high_carry = u64::from(carry);
    }
    debug_assert_eq!(high_carry, 0, "cancellation result fits four limbs");
    [t[N - 4], t[N - 3], t[N - 2], t[N - 1]]
}

/// Canonical integers B^-1, B^-2 and B^-3 modulo q, for B = 2^64.
const RADIX_INVERSES: [[u64; 4]; 3] = [
    [
        0x2d3e_8053_e396_ee4d,
        0xca47_8dbe_ab3c_92cd,
        0xb2d8_f06f_77f5_2a93,
        0x24d6_ba07_f7aa_8f04,
    ],
    [
        0x18ee_753c_76f9_dc6f,
        0x54ad_7e14_a329_e70f,
        0x2b16_366f_4f76_84df,
        0x1331_00d7_1fdf_3579,
    ],
    [
        0x9bac_b016_127c_be4e,
        0x0b20_51fa_3194_4124,
        0xb064_eea4_6091_c76c,
        0x2b06_2aaa_49f8_0c7d,
    ],
];

#[inline(always)]
fn add_rows<const N: usize>(a: [u64; N], b: [u64; N]) -> [u64; N] {
    let mut sum = [0; N];
    let mut carry = false;
    for i in 0..N {
        (sum[i], carry) = a[i].carrying_add(b[i], carry);
    }
    debug_assert!(!carry, "partial sum fits its accumulator");
    sum
}

/// Fixed field coefficients at the four radix offsets of an input.
/// For B = 2^64 and an ordinary field coefficient a, entry j is the
/// canonical integer a·B^(j+2) mod q. Thus the weighted sum for the four
/// limbs of a Montgomery input x represents a·x·B². Removing two low
/// limbs once for the entire row leaves the ordinary Montgomery dot product.
pub(super) struct WeightedRow<const N: usize>([[[u64; 4]; 4]; N]);

impl<const N: usize> WeightedRow<N> {
    /// Expand once alongside the selected width-three parameters.
    pub(super) fn new(row: [Fr; N]) -> Self {
        const {
            assert!(N == 3 || N == 4);
        }
        let radix = Fr::from_raw([0, 1, 0, 0]);
        let inv_radix = Fr::from_raw(RADIX_INVERSES[0]);
        let inv_square = Fr::from_raw(RADIX_INVERSES[1]);
        // from_fr supplies the B^4 factor common to all four entries.
        Self(row.map(|a| {
            [a * inv_square, a * inv_radix, a, a * radix].map(|value| Fe::from_fr(value).0)
        }))
    }

    /// The limb weights accept any four-word integer, including the
    /// unreduced S-box results. Normalize only the complete output row.
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn dot_words(&self, column: [[u64; 4]; N]) -> Fe {
        Fe(reduce_once(self.affine_words(column, [0; 4])))
    }

    /// Include a constant already scaled by B². Input limbs need only fit
    /// four words. The result represents the affine row modulo q.
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn affine_words(&self, column: [[u64; 4]; N], bias: [u64; 4]) -> [u64; 4] {
        // A group of four products is below 4qB < B^5, so only the final
        // combination needs six limbs. With bias < q the total is below
        // (16B + 1)q, so both cancellations leave less than 1.01q.
        #[inline(always)]
        fn term(x: [u64; 4], weights: &[[u64; 4]; 4]) -> [u64; 6] {
            let p0 = mul_word(x[0], weights[0]);
            let p1 = mul_word(x[1], weights[1]);
            let p2 = mul_word(x[2], weights[2]);
            let p3 = mul_word(x[3], weights[3]);
            let [a, b, c, d, e] = add_rows(add_rows(p0, p1), add_rows(p2, p3));
            [a, b, c, d, e, 0]
        }
        // In a partial round, only column zero needs the newest register.
        // Form the three independent terms first.
        let second = term(column[1], &self.0[1]);
        let third = term(column[2], &self.0[2]);
        let fourth = if N == 4 {
            term(column[3], &self.0[3])
        } else {
            [0; 6]
        };
        let [a, b, c, d] = bias;
        let first = term(column[0], &self.0[0]);
        let right = add_rows(add_rows(third, fourth), [a, b, c, d, 0, 0]);
        cancel_low(add_rows(add_rows(first, second), right))
    }
}

/// Compute x²/R mod q for each of the two squares in the fifth power.
/// Return the unreduced representative. With T = x² and K_i = B^-i mod q,
/// H = floor(T/B³) + t₀K₃ + t₁K₂ + t₂K₁ equals T/B³ modulo q. A single
/// ordinary Montgomery step cancels the remaining low word.
///
/// For x < c q, (H + m q)/B < (0.19 c² + 2.05 + 1)q, since q/R < 0.19,
/// sum(K_i) < 2.05 q and m < B. Starting with c = 1, this gives 3.24 q
/// then 5.05 q < R. Thus even before division the sum fits in five limbs.
#[inline(always)]
fn square_unreduced(x: [u64; 4]) -> [u64; 4] {
    let t = square_wide(x);
    let lo = mul_word(t[0], RADIX_INVERSES[2]);
    let mid = mul_word(t[1], RADIX_INVERSES[1]);
    let hi = mul_word(t[2], RADIX_INVERSES[0]);
    let tail = [t[3], t[4], t[5], t[6], t[7]];
    let h = add_rows(add_rows(lo, mid), add_rows(hi, tail));
    cancel_low(h)
}

/// The fixed affine contribution to one partial round, including the
/// translated round constant. All values outside the loop are canonical.
pub(super) struct AffineStep {
    row: WeightedRow<4>,
    bias: [u64; 4],
}

impl AffineStep {
    pub(super) fn new(row: [Fr; 4], bias: Fr) -> Self {
        let radix_squared = Fr::from_raw([0, 0, 1, 0]);
        Self {
            row: WeightedRow::new(row),
            bias: Fe::from_fr(bias * radix_squared).0,
        }
    }

    /// Advance [x_(i−1), x_i, g_(i−2), g_(i−1)] with g_i = x_i^5.
    /// The S-box returns < 1.96q and the affine row < 1.01q. Their
    /// sum is below 3q < B^4, the input bound for reduce_three.
    /// The next x is canonical. The g registers only feed limb weights, so they can
    /// keep the unreduced words until the last change of coordinates.
    #[inline(always)]
    pub(super) fn apply_all(steps: &[Self], initial: [Fe; 4]) -> [Fe; 4] {
        let [mut prev_x, mut x, older, prev] = initial;
        let (mut older_g, mut prev_g) = (older.0, prev.0);
        for step in steps {
            let g = x.pow5_words();
            let mix = step
                .row
                .affine_words([x.0, prev_x.0, prev_g, older_g], step.bias);
            let next = Fe(reduce_three(add_rows(g, mix)));
            (prev_x, x) = (x, next);
            (older_g, prev_g) = (prev_g, g);
        }
        [prev_x, x, Fe(reduce_once(older_g)), Fe(reduce_once(prev_g))]
    }
}

impl Fe {
    pub(super) const ZERO: Self = Self([0; 4]);

    /// Montgomery residue of a canonical integer below `q`.
    #[inline(always)]
    pub(super) fn from_canonical(limbs: [u64; 4]) -> Self {
        debug_assert!(
            limbs.iter().rev().cmp(MODULUS.iter().rev()).is_lt(),
            "canonical limbs are below the modulus"
        );
        Self(limbs).mul(R2)
    }

    /// Residue of a 64-bit integer, equal to the field element `Fr::from(value)`.
    #[inline(always)]
    pub(super) fn from_u64(value: u64) -> Self {
        // For one input limb v, v·(B⁵ mod q) < Bq. Cancel one low word
        // to obtain vB⁴ modulo q. The quotient is below 2q.
        Self(reduce_once(cancel_low(mul_word(value, WORD_FACTOR))))
    }

    /// Residue of a field-crate element, through its canonical encoding.
    pub(super) fn from_fr(value: Fr) -> Self {
        let repr = value.to_repr();
        let bytes = repr.as_ref();
        Self::from_canonical(std::array::from_fn(|limb| {
            u64::from_le_bytes(
                bytes[limb * 8..limb * 8 + 8]
                    .try_into()
                    .expect("eight-byte limb"),
            )
        }))
    }

    /// The one canonical integer below `q` that this residue represents.
    #[inline(always)]
    fn canonical(self) -> [u64; 4] {
        self.mul(Self([1, 0, 0, 0])).0
    }

    /// Canonical little-endian field bytes, identical to `Fr::to_repr`.
    #[inline(always)]
    pub(super) fn to_bytes(self) -> [u8; 32] {
        let limbs = self.canonical();
        let mut bytes = [0_u8; 32];
        for (chunk, limb) in bytes.chunks_exact_mut(8).zip(limbs) {
            chunk.copy_from_slice(&limb.to_le_bytes());
        }
        bytes
    }

    /// Low 64 bits of the canonical integer.
    #[inline(always)]
    pub(super) fn low_u64(self) -> u64 {
        self.canonical()[0]
    }

    /// The same element in the field crate's representation.
    pub(super) fn to_fr(self) -> Fr {
        Fr::from_raw(self.canonical())
    }

    #[inline(always)]
    pub(super) fn add(self, other: Self) -> Self {
        let (d0, carry) = adc(self.0[0], other.0[0], 0);
        let (d1, carry) = adc(self.0[1], other.0[1], carry);
        let (d2, carry) = adc(self.0[2], other.0[2], carry);
        let (d3, carry) = adc(self.0[3], other.0[3], carry);
        debug_assert_eq!(carry, 0, "the sum of two residues is below 2q < 2^256");
        Self(reduce_once([d0, d1, d2, d3]))
    }

    /// Montgomery product `ab / R mod q` (CIOS without the extra carry word).
    #[inline(always)]
    pub(super) fn mul(self, other: Self) -> Self {
        let (a, b) = (self.0, other.0);
        let mut t = [0_u64; 4];
        for &word in &b {
            let (t0, mut product_carry) = mac(t[0], a[0], word, 0);
            let m = t0.wrapping_mul(INV);
            let (_, mut reduce_carry) = mac(t0, m, MODULUS[0], 0);
            for j in 1..4 {
                let (tj, next_product) = mac(t[j], a[j], word, product_carry);
                product_carry = next_product;
                let (shifted, next_reduce) = mac(tj, m, MODULUS[j], reduce_carry);
                reduce_carry = next_reduce;
                t[j - 1] = shifted;
            }
            t[3] = reduce_carry.wrapping_add(product_carry);
        }
        Self(reduce_once(t))
    }

    /// The Poseidon S-box `x^5`.
    // Avoid duplicating both wide squares in every unoptimized round stack frame.
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn pow5(self) -> Self {
        Self(reduce_once(self.pow5_words()))
    }

    /// Fold the low two words of T = x⁴ x independently. Before the two
    /// cancellations the result is congruent to T/B² and bounded by
    /// T/B² + 2Bq < (5.05 · 0.19 + 2/B)q B² < 0.96q B². Hence the
    /// output is below 1.96q. Both squares use a canonical initial x.
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn pow5_words(self) -> [u64; 4] {
        let fourth = square_unreduced(square_unreduced(self.0));
        let t = mul_wide(fourth, self.0);
        let lo = mul_word(t[0], RADIX_INVERSES[1]);
        let hi = mul_word(t[1], RADIX_INVERSES[0]);
        let [a, b, c, d, e] = add_rows(lo, hi);
        cancel_low(add_rows(
            [a, b, c, d, e, 0],
            [t[2], t[3], t[4], t[5], t[6], t[7]],
        ))
    }

    /// `row · column` with one reduction for the whole sum.
    #[inline(always)]
    pub(super) fn dot<const N: usize>(row: [Self; N], column: [Self; N]) -> Self {
        const {
            assert!(N >= 2 && N <= 4);
            assert!(MODULUS[3] < 1 << 62); // 4q < R
        }
        let mut sum = mul_wide(row[0].0, column[0].0);
        for i in 1..N {
            sum = add_rows(sum, mul_wide(row[i].0, column[i].0));
        }
        Self(reduce_once(cancel_low(sum)))
    }
}

impl std::ops::AddAssign for Fe {
    #[inline(always)]
    fn add_assign(&mut self, other: Self) {
        *self = self.add(other);
    }
}

/// The residue of one, used by the sponge padding.
pub(super) fn one() -> Fe {
    Fe::from_u64(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use halo2curves::ff::Field;

    fn xorshift(seed: &mut u64) -> u64 {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed
    }

    fn random_fr(seed: &mut u64) -> Fr {
        Fr::from_raw(std::array::from_fn(|_| xorshift(seed)))
    }

    fn edge_values() -> Vec<Fr> {
        vec![
            Fr::ZERO,
            Fr::ONE,
            -Fr::ONE,
            Fr::from(2),
            -Fr::from(2),
            Fr::from(u64::MAX),
            Fr::from_raw([0, 0, 0, 1 << 61]),
            Fr::from_raw([u64::MAX, u64::MAX, u64::MAX, 0x3064_4e72_e131_a028]),
        ]
    }

    #[test]
    fn modulus_inverse_and_montgomery_constants_match_the_field_crate() {
        assert_eq!(
            MODULUS[0].wrapping_mul(INV),
            u64::MAX,
            "q * INV = -1 mod 2^64"
        );
        let modulus_hex = MODULUS
            .iter()
            .rev()
            .map(|limb| format!("{limb:016x}"))
            .collect::<String>();
        assert_eq!(format!("0x{modulus_hex}"), Fr::MODULUS);
        assert!(MODULUS[3] < (u64::MAX >> 1) - 1, "no-carry CIOS bound");
        // R2 is the integer 2^512 mod q, computed here independently in the field crate.
        assert_eq!(Fr::from_raw(R2.0), Fr::from(2).pow_vartime([512]));
        assert_eq!(one().to_fr(), Fr::ONE);
        assert_eq!(Fe::ZERO.to_fr(), Fr::ZERO);
    }

    #[test]
    fn single_word_conversion_matches_full_montgomery_reduction() {
        assert_eq!(Fr::from_raw(WORD_FACTOR), Fr::from(2).pow_vartime([320]));
        let mut seed = 0xfeb2_8254_b693_d179;
        for word in [0, 1, u64::MAX - 1, u64::MAX]
            .into_iter()
            .chain(MODULUS)
            .chain((0..2048).map(|_| xorshift(&mut seed)))
        {
            assert_eq!(Fe::from_u64(word), Fe::from_canonical([word, 0, 0, 0]));
        }
    }

    #[test]
    fn conversions_round_trip_through_canonical_bytes() {
        let mut seed = 0x5851_f42d_4c95_7f2d;
        let mut values = edge_values();
        values.extend((0..2000).map(|_| random_fr(&mut seed)));
        for value in values {
            let residue = Fe::from_fr(value);
            assert_eq!(residue.to_fr(), value);
            let repr: [u8; 32] = value.to_repr().into();
            assert_eq!(residue.to_bytes(), repr);
            assert_eq!(
                residue.low_u64(),
                u64::from_le_bytes(repr[..8].try_into().unwrap())
            );
        }
        for value in [0, 1, 2, 0xffff_ffff, u64::MAX, MODULUS[0], MODULUS[3]] {
            assert_eq!(Fe::from_u64(value).to_fr(), Fr::from(value));
        }
    }

    #[test]
    fn arithmetic_matches_the_field_crate_on_random_and_boundary_values() {
        let mut seed = 0x2545_f491_4f6c_dd1d;
        let mut values = edge_values();
        values.extend((0..400).map(|_| random_fr(&mut seed)));
        for (index, &a) in values.iter().enumerate() {
            let b = values[(index * 7 + 3) % values.len()];
            let c = values[(index * 13 + 5) % values.len()];
            let (fa, fb, fc) = (Fe::from_fr(a), Fe::from_fr(b), Fe::from_fr(c));
            assert_eq!(fa.add(fb).to_fr(), a + b);
            assert_eq!(fa.mul(fb).to_fr(), a * b);
            assert_eq!(fa.pow5().to_fr(), a.square().square() * a);
            assert_eq!(Fe::dot([fa, fb], [fb, fc]).to_fr(), a * b + b * c);
            assert_eq!(
                Fe::dot([fa, fb, fc], [fc, fa, fb]).to_fr(),
                a * c + b * a + c * b
            );
            assert_eq!(
                Fe::dot([fa, fb, fc, fa], [fc, fa, fb, fa]).to_fr(),
                a * c + b * a + c * b + a.square()
            );
            let mut sum = fa;
            sum += fc;
            assert_eq!(sum.to_fr(), a + c);
        }
    }

    #[test]
    fn weighted_rows_match_the_field_and_direct_products() {
        fn check<const N: usize>(row: [Fr; N], column: [Fe; N]) {
            let result = WeightedRow::new(row).dot_words(column.map(|x| x.0));
            assert_eq!(result, Fe::dot(row.map(Fe::from_fr), column));
            let expected = row
                .into_iter()
                .zip(column)
                .fold(Fr::ZERO, |sum, (a, x)| sum + a * x.to_fr());
            assert_eq!(result.to_fr(), expected);
        }

        let mut top = MODULUS;
        top[0] -= 1;
        for a in edge_values() {
            check([a; 3], [Fe(top); 3]);
            check([a; 4], [Fe(top); 4]);
        }
        let mut seed = 0x2c41_3d58_a77e_114a;
        for _ in 0..512 {
            let row = std::array::from_fn(|_| random_fr(&mut seed));
            let col = std::array::from_fn(|_| Fe::from_fr(random_fr(&mut seed)));
            check::<4>(row, col);
            check([row[0], row[1], row[2]], [col[0], col[1], col[2]]);
        }
    }

    #[test]
    fn full_mds_rows_accept_unreduced_sbox_words() {
        let mut seed = 0xd196_f1b2_68fe_b9d3;
        let mut saw_unreduced = false;
        for _ in 0..512 {
            let row = std::array::from_fn::<_, 3, _>(|_| random_fr(&mut seed));
            let inputs = std::array::from_fn::<_, 3, _>(|_| random_fr(&mut seed));
            let powers = inputs.map(|x| Fe::from_fr(x).pow5_words());
            saw_unreduced |= powers
                .iter()
                .any(|x| x.iter().rev().cmp(MODULUS.iter().rev()).is_ge());
            let expected = row
                .into_iter()
                .zip(inputs)
                .fold(Fr::ZERO, |sum, (a, x)| sum + a * x.square().square() * x);
            assert_eq!(
                WeightedRow::new(row).dot_words(powers),
                Fe::from_fr(expected)
            );
        }
        assert!(saw_unreduced);
    }

    #[test]
    fn wide_row_addition_propagates_a_carry_across_every_limb() {
        for stop in 1..8 {
            let mut words = [0; 8];
            words[..stop].fill(u64::MAX);
            let mut one = [0; 8];
            one[0] = 1;
            let mut expected = [0; 8];
            expected[stop] = 1;
            assert_eq!(add_rows(words, one), expected);
        }
    }

    #[test]
    fn cancellations_preserve_exact_words_including_zero_and_full_carries() {
        // Independent schoolbook cancellation adds every product, including
        // the low limb cancelled implicitly by the optimized carry chain.
        fn check<const N: usize>(mut t: [u64; N]) {
            let actual = cancel_low(t);
            let mut high = 0;
            for i in 0..N - 4 {
                let m = t[i].wrapping_mul(INV);
                let mut carry = 0;
                for (j, q) in MODULUS.into_iter().enumerate() {
                    (t[i + j], carry) = mac(t[i + j], m, q, carry);
                }
                (t[i + 4], high) = adc(t[i + 4], carry, high);
                assert_eq!(t[i], 0);
            }
            assert_eq!(high, 0);
            assert_eq!(actual, t[N - 4..]);
        }

        fn cases<const N: usize>() {
            check([0; N]);
            let mut top = [u64::MAX; N];
            top[N - 1] = MODULUS[3] - 1;
            for i in 0..N {
                let mut words = top;
                words[i] = 0;
                check(words);
            }
            check(top);
            let mut seed = 0x6951_5283_65c0_b92a;
            for _ in 0..512 {
                let mut words = std::array::from_fn::<_, N, _>(|_| xorshift(&mut seed));
                words[N - 1] %= MODULUS[3];
                check(words);
            }
        }
        cases::<5>();
        cases::<6>();
        cases::<8>();
    }

    #[test]
    fn partial_round_reduction_handles_high_limb_ties_and_extremes() {
        let twice = add_rows(MODULUS, MODULUS);
        let mut max = add_rows(MODULUS, twice);
        max[0] -= 1;
        let check = |x| assert_eq!(reduce_three(x), reduce_once(reduce_once(x)));
        check([0; 4]);
        check(max);
        for boundary in [MODULUS, twice] {
            for high in (boundary[3] - 1)..=(boundary[3] + 1) {
                for lower in [0, u64::MAX] {
                    check([lower, lower, lower, high]);
                }
                for delta in [-1, 0, 1] {
                    let mut x = boundary;
                    x[0] = x[0].wrapping_add_signed(delta);
                    x[3] = high;
                    check(x);
                }
            }
        }
        let mut seed = 0x334b_1c7a_c4de_91ff;
        for _ in 0..4096 {
            let mut x = std::array::from_fn(|_| xorshift(&mut seed));
            x[3] %= max[3];
            check(x);
        }
    }

    #[test]
    fn affine_steps_match_each_field_register_with_deferred_normalization() {
        let mut seed = 0x6fd9_9e96_cae4_52ec;
        let mut top = MODULUS;
        top[0] -= 1;
        let top = Fe(top);
        // Force a sum above 2q. A zero linear row plus the raw residue
        // q−1 leaves the unreduced fifth power responsible for the carry.
        let x = (0..1024)
            .map(|_| Fe::from_fr(random_fr(&mut seed)))
            .find(|x| {
                x.pow5_words()
                    .iter()
                    .rev()
                    .cmp(MODULUS.iter().rev())
                    .is_gt()
            })
            .expect("the fixed sequence exercises the second subtraction");
        let initial = [top, x, Fe::ZERO, one()];
        let mut expected = initial.map(Fe::to_fr);
        let mut steps = Vec::new();
        for i in 0..55 {
            let (row, bias) = if i == 0 {
                ([Fr::ZERO; 4], top.to_fr())
            } else {
                (
                    std::array::from_fn(|_| random_fr(&mut seed)),
                    random_fr(&mut seed),
                )
            };
            steps.push(AffineStep::new(row, bias));
            let [prev, x, older, g] = expected;
            let power = x.square().square() * x;
            let mix = row
                .into_iter()
                .zip([x, prev, g, older])
                .fold(bias, |sum, (a, b)| sum + a * b);
            expected = [x, power + mix, g, power];
            assert_eq!(
                AffineStep::apply_all(&steps, initial),
                expected.map(Fe::from_fr),
                "step {i}"
            );
        }
    }

    #[test]
    fn radix_inverses_and_unreduced_squares_match_the_field() {
        let radix = Fr::from_raw([0, 1, 0, 0]);
        for (i, k) in RADIX_INVERSES.into_iter().enumerate() {
            assert_eq!(Fr::from_raw(k) * radix.pow_vartime([i as u64 + 1]), Fr::ONE);
        }
        // Verify the strict bounds by rounding upper limbs outwards.
        let top = u128::from(MODULUS[3]);
        let sum: u128 = RADIX_INVERSES.iter().map(|k| u128::from(k[3]) + 1).sum();
        assert!(100 * (top + 1) < 19 * (1u128 << 64));
        assert!(100 * sum < 205 * top);
        let r_inv = radix.pow_vartime([4]).invert().unwrap();
        let mut seed = 0x3c1f_4b80_7120_d52a;
        let values = edge_values()
            .into_iter()
            .chain((0..512).map(|_| random_fr(&mut seed)));
        for x in values {
            let mut words = Fe::from_fr(x).0;
            let mut expected = x;
            for _ in 0..2 {
                words = square_unreduced(words);
                expected = expected.square();
                assert_eq!(Fr::from_raw(words) * r_inv, expected);
            }
        }
    }

    #[test]
    fn exact_square_matches_all_eight_product_limbs() {
        let check = |words: [u64; 4]| {
            assert_eq!(square_wide(words), mul_wide(words, words));
        };
        let mut seed = 0x82dc_0d3a_b841_c142;
        check([0; 4]);
        check([u64::MAX; 4]);
        for i in 0..4 {
            let mut words = [u64::MAX; 4];
            words[i] = 0;
            check(words);
            check(words.map(|x| !x));
        }
        for _ in 0..1_024 {
            check(std::array::from_fn(|_| xorshift(&mut seed)));
        }
    }

    #[test]
    fn wide_product_matches_schoolbook_before_reduction() {
        // Check all 512 bits, including carries that might be masked by reduction.
        let check = |a: Fe, b: Fe| {
            let mut expected = [0; 8];
            for (i, x) in a.0.into_iter().enumerate() {
                let mut carry = 0;
                for (j, y) in b.0.into_iter().enumerate() {
                    (expected[i + j], carry) = mac(expected[i + j], x, y, carry);
                }
                expected[i + 4] = carry;
            }
            assert_eq!(mul_wide(a.0, b.0), expected);
        };
        let mut top = MODULUS;
        top[0] -= 1;
        let mut residues = edge_values()
            .into_iter()
            .map(Fe::from_fr)
            .collect::<Vec<_>>();
        residues.extend([Fe(top), Fe([u64::MAX, u64::MAX, u64::MAX, MODULUS[3] - 1])]);
        for &a in &residues {
            for &b in &residues {
                check(a, b);
            }
        }
        let mut seed = 0x9124_ae31_56bd_f079;
        for _ in 0..1024 {
            check(
                Fe::from_fr(random_fr(&mut seed)),
                Fe::from_fr(random_fr(&mut seed)),
            );
        }
    }

    #[test]
    fn dot_accumulates_maximum_montgomery_residues_without_overflow() {
        // q-1 in the raw limbs represents -1/R in the field.
        let mut top = MODULUS;
        top[0] -= 1;
        let top = Fe(top);
        let square = Fr::from(2).pow_vartime([512]).invert().unwrap();
        assert_eq!(Fe::dot([top; 2], [top; 2]).to_fr(), Fr::from(2) * square);
        assert_eq!(Fe::dot([top; 3], [top; 3]).to_fr(), Fr::from(3) * square);
        assert_eq!(Fe::dot([top; 4], [top; 4]).to_fr(), Fr::from(4) * square);
    }
}
