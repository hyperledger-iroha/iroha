//! Radix-2 number-theoretic transforms over Goldilocks subgroups and their cosets.
//!
//! A [`Domain`] is the multiplicative subgroup `H = <w>` of size `2^log_n`. Its transforms map
//! natural-order evaluations on `shift * H` to natural-order coefficients and back. Low-degree
//! extensions evaluate a polynomial on `blowup` cosets of `H` with one size-`n` transform each,
//! which keeps every transform cache-resident.

use crate::field::{Fp, Fp4, MontgomeryTwiddle};

/// Twiddle tables for one power-of-two subgroup.
#[derive(Clone, Debug)]
pub struct Domain {
    log_n: u32,
    generator: Fp,
    /// `w^i` for `i < n/2`.
    twiddles: Vec<Fp>,
    /// Stage tables concatenated: stage with half-size `h` holds `w_{2h}^j`, `j < h`, at offset `h - 1`.
    stage_twiddles: Vec<Fp>,
    /// The same for `w^-1`.
    stage_inverse_twiddles: Vec<Fp>,
    n_inverse: Fp,
}

fn bit_reverse_permute<T: Copy>(values: &mut [T]) {
    let n = values.len();
    if n <= 2 {
        return;
    }
    let shift = usize::BITS - n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> shift;
        if i < j {
            values.swap(i, j);
        }
    }
}

fn stage_tables(generator: Fp, log_n: u32) -> Vec<Fp> {
    let n = 1usize << log_n;
    let mut out = Vec::with_capacity(n);
    let mut half = 1usize;
    while half < n {
        // w_{2h} = generator^(n / 2h)
        let step = generator.pow((n / (2 * half)) as u64);
        let mut w = Fp::ONE;
        for _ in 0..half {
            out.push(w);
            w *= step;
        }
        half *= 2;
    }
    out
}

fn dit(values: &mut [Fp], stages: &[Fp]) {
    let n = values.len();
    bit_reverse_permute(values);
    for pair in values.chunks_exact_mut(2) {
        let (u, v) = (pair[0], pair[1]);
        pair[0] = u + v;
        pair[1] = u - v;
    }
    let mut half = 2;
    while half < n {
        let tw = &stages[half - 1..2 * half - 1];
        for block in values.chunks_exact_mut(2 * half) {
            let (lo, hi) = block.split_at_mut(half);
            for ((l, h), w) in lo.iter_mut().zip(hi.iter_mut()).zip(tw) {
                let t = *h * *w;
                let u = *l;
                *l = u + t;
                *h = u - t;
            }
        }
        half *= 2;
    }
}

/// Powers `c^i` of each coset shift of a low-degree extension, shared by every column.
#[derive(Clone, Debug)]
pub struct CosetPowers {
    /// `powers[j][i] = (shift * v^j)^i`.
    pub powers: Vec<Vec<Fp>>,
}

impl CosetPowers {
    /// Precomputes the `blowup` coset shifts `shift * v^j` of the extension of `domain`.
    pub fn new(domain: &Domain, blowup: usize, shift: Fp) -> Self {
        let n = domain.size();
        let v = Fp::two_adic_generator(domain.log_n() + blowup.trailing_zeros());
        let mut coset_shift = shift;
        let mut powers = Vec::with_capacity(blowup);
        for _ in 0..blowup {
            let mut row = Vec::with_capacity(n);
            let mut p = Fp::ONE;
            for _ in 0..n {
                row.push(p);
                p *= coset_shift;
            }
            powers.push(row);
            coset_shift *= v;
        }
        Self { powers }
    }
}

/// A radix-2 extension plan for the prover's fixed multiplicative cosets.
pub(crate) struct CosetTransforms {
    n: usize,
    /// For half-width h and g = n / (2h) blocks, each block's twist is at g + block.
    factors: Vec<Vec<MontgomeryTwiddle>>,
    swaps: Vec<(usize, usize)>,
}

impl CosetTransforms {
    pub(crate) fn new(domain: &Domain, blowup: usize, shift: Fp) -> Self {
        let n = domain.size();
        let root = Fp::two_adic_generator(domain.log_n() + blowup.trailing_zeros());
        let reversed: Vec<_> = (0..n)
            .map(|i| i.reverse_bits() >> (usize::BITS - domain.log_n()))
            .collect();
        let swaps = reversed
            .iter()
            .copied()
            .enumerate()
            .filter(|&(i, j)| i < j)
            .collect();
        let mut coset = shift;
        let mut factors = Vec::with_capacity(blowup);
        for _ in 0..blowup {
            let mut row = vec![MontgomeryTwiddle::default(); n];
            let mut half = n / 2;
            while half != 0 {
                let block_len = 2 * half;
                let groups = n / block_len;
                let mut twist = coset.pow(half as u64);
                let step = domain.element(half);
                for &index in &reversed[..groups] {
                    row[groups + index / block_len] = MontgomeryTwiddle::new(twist);
                    twist *= step;
                }
                half /= 2;
            }
            factors.push(row);
            coset *= root;
        }
        Self { n, factors, swaps }
    }

    #[cfg(all(feature = "metal", target_os = "macos", target_arch = "aarch64"))]
    pub(crate) fn column_size(&self) -> usize {
        self.n
    }

    #[cfg(all(feature = "metal", target_os = "macos", target_arch = "aarch64"))]
    pub(crate) fn metal_twiddles(&self) -> Vec<u64> {
        self.factors
            .iter()
            .flatten()
            .map(|factor| factor.scaled_word())
            .collect()
    }

    pub(crate) fn blowup(&self) -> usize {
        self.factors.len()
    }

    /// Writes all cosets in coset-major order and their points in natural order.
    pub(crate) fn extend_into(&self, coefficients: &[Fp], out: &mut [Fp]) {
        assert_eq!(coefficients.len(), self.n);
        assert_eq!(out.len(), self.n * self.blowup());
        if coefficients[1..].iter().all(|value| value.is_zero()) {
            out.fill(coefficients[0]);
            return;
        }
        for (coset, dst) in self.factors.iter().zip(out.chunks_exact_mut(self.n)) {
            self.transform(coefficients, coset, dst);
        }
    }

    /// Writes a single coset, used by the quotient evaluator for public columns.
    pub(crate) fn evaluate_coset_into(&self, j: usize, coefficients: &[Fp], out: &mut [Fp]) {
        assert_eq!(coefficients.len(), self.n);
        assert_eq!(out.len(), self.n);
        let factors = &self.factors[j];
        if coefficients[1..].iter().all(|value| value.is_zero()) {
            out.fill(coefficients[0]);
            return;
        }
        self.transform(coefficients, factors, out);
    }

    fn transform(&self, coefficients: &[Fp], factors: &[MontgomeryTwiddle], out: &mut [Fp]) {
        // At the even/odd powers of a root of order 2h, x^h takes the two
        // values ±twist. Split f = f_lo + X^h f_hi into the two half domains.
        let mut half = self.n / 2;
        let (low, high) = coefficients.split_at(half);
        let (even, odd) = out.split_at_mut(half);
        for (((dst_even, dst_odd), &a), &b) in even.iter_mut().zip(odd).zip(low).zip(high) {
            (*dst_even, *dst_odd) = factors[1].butterfly(a, b);
        }
        half /= 2;
        while half != 0 {
            let groups = self.n / (2 * half);
            for (block, &twist) in out
                .chunks_exact_mut(2 * half)
                .zip(&factors[groups..2 * groups])
            {
                let (even, odd) = block.split_at_mut(half);
                for (a, b) in even.iter_mut().zip(odd) {
                    (*a, *b) = twist.butterfly(*a, *b);
                }
            }
            half /= 2;
        }
        // The low frequency bits were selected first.
        for &(i, j) in &self.swaps {
            out.swap(i, j);
        }
    }
}

/// Extension of the trace whose value at ω^k is k/n. A cyclic shift of the trace
/// rotates every LDE coset by the same number of positions.
pub(crate) struct IntervalExtension<'a> {
    domain: &'a Domain,
    cosets: &'a CosetTransforms,
    ramp: std::sync::OnceLock<Vec<Fp>>,
}

impl<'a> IntervalExtension<'a> {
    pub(crate) fn new(domain: &'a Domain, cosets: &'a CosetTransforms) -> Self {
        Self {
            domain,
            cosets,
            ramp: std::sync::OnceLock::new(),
        }
    }

    /// Extend a trace given by a constant plus a few disjoint constant runs.
    pub(crate) fn try_extend(&self, trace: &[Fp], out: &mut [Fp]) -> bool {
        const MAX_RUNS: usize = 4;
        let n = self.domain.size();
        assert_eq!(trace.len(), n);
        assert_eq!(out.len(), n * self.cosets.blowup());
        let base = trace[0];
        let mut runs = [(0, 0, Fp::ZERO); MAX_RUNS];
        let mut count = 0;
        let mut area = Fp::ZERO;
        let mut cursor = 0;
        while let Some(offset) = trace[cursor..].iter().position(|&x| x != base) {
            if count == MAX_RUNS {
                return false;
            }
            let start = cursor + offset;
            let high = trace[start];
            let end = trace[start..]
                .iter()
                .position(|&x| x != high)
                .map_or(n, |k| start + k);
            let delta = high - base;
            runs[count] = (start, end, delta);
            count += 1;
            area += delta * Fp::new((end - start) as u64);
            cursor = end;
        }
        let mean = base + area * self.domain.n_inverse;
        out.fill(mean);
        if count == 0 {
            return true;
        }
        // For R(ω^k) = k/n, the indicator of [a,b) at X is
        // (b-a)/n + R(ω^-b X) - R(ω^-a X). Add one such polynomial per run.
        let ramp = self.ramp.get_or_init(|| {
            let mut coefficients: Vec<_> = (0..n).map(|k| Fp::new(k as u64)).collect();
            self.domain.inverse(&mut coefficients);
            for x in &mut coefficients {
                *x *= self.domain.n_inverse;
            }
            let mut values = vec![Fp::ZERO; n * self.cosets.blowup()];
            self.cosets.extend_into(&coefficients, &mut values);
            values
        });
        for (source, dest) in ramp.chunks_exact(n).zip(out.chunks_exact_mut(n)) {
            for &(start, end, delta) in &runs[..count] {
                for (lo, hi) in [(0, start), (start, end), (end, n)] {
                    let left = lo.wrapping_sub(end) & (n - 1);
                    let right = lo.wrapping_sub(start) & (n - 1);
                    let len = hi - lo;
                    let cells = dest[lo..hi]
                        .iter_mut()
                        .zip(&source[left..left + len])
                        .zip(&source[right..right + len]);
                    if delta == Fp::ONE {
                        for ((value, &a), &b) in cells {
                            *value += a - b;
                        }
                    } else if delta == -Fp::ONE {
                        for ((value, &a), &b) in cells {
                            *value += b - a;
                        }
                    } else {
                        for ((value, &a), &b) in cells {
                            *value += delta * (a - b);
                        }
                    }
                }
            }
        }
        true
    }
}

impl Domain {
    /// Builds the subgroup of size `2^log_n`.
    ///
    /// # Panics
    /// Panics if `log_n` is zero or exceeds the field's two-adicity.
    pub fn new(log_n: u32) -> Self {
        assert!((1..=32).contains(&log_n), "domain size must be 2^1..2^32");
        let n = 1usize << log_n;
        let generator = Fp::two_adic_generator(log_n);
        let generator_inverse = generator.inverse().expect("root of unity is nonzero");
        let mut twiddles = Vec::with_capacity(n / 2);
        let mut inverse_twiddles = Vec::with_capacity(n / 2);
        let (mut w, mut w_inv) = (Fp::ONE, Fp::ONE);
        for _ in 0..n / 2 {
            twiddles.push(w);
            inverse_twiddles.push(w_inv);
            w *= generator;
            w_inv *= generator_inverse;
        }
        let n_inverse = Fp::new(n as u64).inverse().expect("n is nonzero");
        let _ = inverse_twiddles;
        Self {
            log_n,
            generator,
            twiddles,
            stage_twiddles: stage_tables(generator, log_n),
            stage_inverse_twiddles: stage_tables(generator_inverse, log_n),
            n_inverse,
        }
    }

    /// `log2` of the size.
    pub const fn log_n(&self) -> u32 {
        self.log_n
    }

    /// The size.
    pub const fn size(&self) -> usize {
        1 << self.log_n
    }

    /// The generator `w`.
    pub const fn generator(&self) -> Fp {
        self.generator
    }

    /// `w^i`.
    pub fn element(&self, i: usize) -> Fp {
        let n = self.size();
        let i = i % n;
        if i < n / 2 {
            self.twiddles[i]
        } else {
            -self.twiddles[i - n / 2]
        }
    }

    /// Coefficients (natural order) to evaluations `f(w^k)` (natural order).
    ///
    /// # Panics
    /// Panics if the slice length differs from the domain size.
    pub fn forward(&self, values: &mut [Fp]) {
        assert_eq!(values.len(), self.size());
        dit(values, &self.stage_twiddles);
    }

    /// Evaluations `f(w^k)` to coefficients.
    ///
    /// # Panics
    /// Panics if the slice length differs from the domain size.
    pub fn inverse(&self, values: &mut [Fp]) {
        assert_eq!(values.len(), self.size());
        // A constant trace column interpolates to its value in coefficient zero.
        if values[1..].iter().all(|&value| value == values[0]) {
            values[1..].fill(Fp::ZERO);
            return;
        }
        dit(values, &self.stage_inverse_twiddles);
        for v in values.iter_mut() {
            *v *= self.n_inverse;
        }
    }

    /// Coefficients to evaluations on the coset `shift * H`.
    pub fn forward_on_coset(&self, values: &mut [Fp], shift: Fp) {
        let mut power = Fp::ONE;
        for v in values.iter_mut() {
            *v *= power;
            power *= shift;
        }
        self.forward(values);
    }

    /// Evaluations on `shift * H` to coefficients.
    pub fn inverse_on_coset(&self, values: &mut [Fp], shift: Fp) {
        self.inverse(values);
        let shift_inverse = shift.inverse().expect("coset shift is nonzero");
        let mut power = Fp::ONE;
        for v in values.iter_mut() {
            *v *= power;
            power *= shift_inverse;
        }
    }

    /// Writes the low-degree extension of `coefficients` into `out` (coset-major: coset `j` occupies
    /// `out[j*n..(j+1)*n]`), using precomputed coset powers.
    pub fn low_degree_extend_into(
        &self,
        coefficients: &[Fp],
        powers: &CosetPowers,
        out: &mut [Fp],
    ) {
        let n = self.size();
        assert_eq!(coefficients.len(), n);
        assert_eq!(out.len(), n * powers.powers.len());
        // The constant term has the same value at every point of every coset.
        // CosetPowers is publicly constructible; retain the generic path for custom tables.
        if coefficients[1..].iter().all(|value| value.is_zero())
            && powers
                .powers
                .iter()
                .all(|coset| coset.len() == n && coset[0] == Fp::ONE)
        {
            out.fill(coefficients[0]);
            return;
        }
        for (chunk, coset) in out.chunks_exact_mut(n).zip(&powers.powers) {
            for ((o, c), p) in chunk.iter_mut().zip(coefficients).zip(coset) {
                *o = *c * *p;
            }
            self.forward(chunk);
        }
    }

    /// Evaluates coefficients on the `blowup` cosets `shift * v^j * H`, `v` a primitive
    /// `blowup*n`-th root. Coset `j` position `k` is the point `shift * v^(j + blowup*k)`, i.e. LDE
    /// index `j + blowup*k` of the domain `shift * <v>`.
    pub fn low_degree_extend(&self, coefficients: &[Fp], blowup: usize, shift: Fp) -> Vec<Vec<Fp>> {
        let n = self.size();
        assert_eq!(coefficients.len(), n);
        let log_blowup = blowup.trailing_zeros();
        let v = Fp::two_adic_generator(self.log_n + log_blowup);
        let mut coset_shift = shift;
        let mut out = Vec::with_capacity(blowup);
        for _ in 0..blowup {
            let mut buffer = coefficients.to_vec();
            self.forward_on_coset(&mut buffer, coset_shift);
            out.push(buffer);
            coset_shift *= v;
        }
        out
    }
}

/// Barycentric weights `w^k / (z - w^k)` scaled by `(z^n - 1)/n`, so that
/// `f(z) = sum_k f(w^k) * weight_k` for every polynomial of degree `< n`.
///
/// # Panics
/// Panics if `z` lies in the subgroup.
pub fn barycentric_weights(domain: &Domain, z: Fp4) -> Vec<Fp4> {
    let n = domain.size();
    let mut points = Vec::with_capacity(domain.log_n as usize);
    let mut point = z;
    for _ in 0..domain.log_n {
        points.push(point);
        point = point.square();
    }
    assert!(
        point != Fp4::ONE,
        "evaluation point lies in the trace domain"
    );

    // L_{±r,2h}(x) = L_{r²,h}(x²) · (1 ± x/r)/2. Apply all factors of 1/2
    // up front, then expand each squared-domain weight into its two children.
    let mut weights = vec![Fp4::ZERO; n];
    weights[0] = Fp4::from_base(domain.n_inverse);
    let mut half = 1;
    for point in points.into_iter().rev() {
        let inverse_roots = &domain.stage_inverse_twiddles[half - 1..2 * half - 1];
        let (plus, minus) = weights[..2 * half].split_at_mut(half);
        for ((parent, sibling), &inverse_root) in plus.iter_mut().zip(minus).zip(inverse_roots) {
            let odd = (*parent * point).mul_base(inverse_root);
            *sibling = *parent - odd;
            *parent += odd;
        }
        half *= 2;
    }
    weights
}

/// `sum_k values[k] * weights[k]` for base-field values.
pub fn evaluate_with_weights(values: &[Fp], weights: &[Fp4]) -> Fp4 {
    Fp4::weighted_sum(values.iter().copied().zip(weights.iter().copied()))
}

/// Evaluates a polynomial given by base-field coefficients at an extension point (Horner).
pub fn evaluate_coefficients(coefficients: &[Fp], z: Fp4) -> Fp4 {
    let mut acc = Fp4::ZERO;
    for c in coefficients.iter().rev() {
        acc = (acc * z).add_base(*c);
    }
    acc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive_eval(coefficients: &[Fp], x: Fp) -> Fp {
        coefficients
            .iter()
            .rev()
            .fold(Fp::ZERO, |acc, c| acc * x + *c)
    }

    #[test]
    fn forward_matches_naive_evaluation_and_inverts() {
        for log_n in [1u32, 2, 3, 6, 10] {
            let domain = Domain::new(log_n);
            let coefficients: Vec<Fp> = (0..domain.size() as u64)
                .map(|i| Fp::new(i * i + 3))
                .collect();
            let mut values = coefficients.clone();
            domain.forward(&mut values);
            for (k, v) in values.iter().enumerate() {
                assert_eq!(*v, naive_eval(&coefficients, domain.element(k)));
            }
            domain.inverse(&mut values);
            assert_eq!(values, coefficients);
            let shift = Fp::new(7);
            let mut coset = coefficients.clone();
            domain.forward_on_coset(&mut coset, shift);
            for (k, v) in coset.iter().enumerate() {
                assert_eq!(*v, naive_eval(&coefficients, shift * domain.element(k)));
            }
            domain.inverse_on_coset(&mut coset, shift);
            assert_eq!(coset, coefficients);
        }
    }

    #[test]
    fn lde_cosets_cover_the_large_domain() {
        let domain = Domain::new(4);
        let coefficients: Vec<Fp> = (0..16u64).map(|i| Fp::new(5 * i + 1)).collect();
        let shift = Fp::new(7);
        let cosets = domain.low_degree_extend(&coefficients, 4, shift);
        let big = Fp::two_adic_generator(6);
        for (j, coset) in cosets.iter().enumerate() {
            for (k, v) in coset.iter().enumerate() {
                let x = shift * big.pow((j + 4 * k) as u64);
                assert_eq!(*v, naive_eval(&coefficients, x));
            }
        }
    }

    #[test]
    fn inverse_reconstructs_constant_and_nearly_constant_evaluations() {
        let domain = Domain::new(4);
        let n = domain.size();
        for different in [None, Some(0), Some(n - 1)] {
            let mut evaluations = vec![Fp::new(11); n];
            if let Some(index) = different {
                evaluations[index] += Fp::ONE;
            }
            let mut coefficients = evaluations.clone();
            domain.inverse(&mut coefficients);
            for (k, expected) in evaluations.into_iter().enumerate() {
                assert_eq!(naive_eval(&coefficients, domain.element(k)), expected);
            }
        }
    }

    #[test]
    fn precomputed_lde_matches_horner_for_constant_sparse_and_dense_polynomials() {
        let domain = Domain::new(4);
        let n = domain.size();
        let blowup = 4;
        let shift = Fp::new(7);
        let powers = CosetPowers::new(&domain, blowup, shift);
        let big = Fp::two_adic_generator(domain.log_n() + blowup.trailing_zeros());
        let mut constant = vec![Fp::ZERO; n];
        constant[0] = Fp::new(123);
        let mut linear = constant.clone();
        linear[1] = Fp::ONE;
        let mut highest = constant.clone();
        highest[n - 1] = Fp::ONE;
        let dense = (0..n as u64).map(|i| Fp::new(i * i + 3)).collect();
        for coefficients in [vec![Fp::ZERO; n], constant, linear, highest, dense] {
            let mut out = vec![Fp::new(999); n * blowup];
            domain.low_degree_extend_into(&coefficients, &powers, &mut out);
            for (j, coset) in out.chunks_exact(n).enumerate() {
                for (k, value) in coset.iter().enumerate() {
                    let point = shift * big.pow((j + blowup * k) as u64);
                    assert_eq!(*value, naive_eval(&coefficients, point));
                }
            }
        }
    }

    #[test]
    fn interval_extensions_match_horner_for_every_small_interval() {
        for log_n in [1, 2, 4] {
            let domain = Domain::new(log_n);
            let n = domain.size();
            let shift = Fp::new(7);
            let cosets = CosetTransforms::new(&domain, 4, shift);
            let intervals = IntervalExtension::new(&domain, &cosets);
            let root = Fp::two_adic_generator(log_n + 2);
            let mut actual = vec![Fp::ZERO; 4 * n];
            for start in 0..=n {
                for end in start..=n {
                    let mut trace = vec![-Fp::new(9); n];
                    trace[start..end].fill(Fp::new(13));
                    assert!(intervals.try_extend(&trace, &mut actual));
                    domain.inverse(&mut trace);
                    for (j, coset) in actual.chunks_exact(n).enumerate() {
                        for (k, &value) in coset.iter().enumerate() {
                            let point = shift * root.pow((j + 4 * k) as u64);
                            assert_eq!(value, naive_eval(&trace, point));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn sparse_runs_match_dense_extension_through_the_cutoff() {
        let domain = Domain::new(5);
        let n = domain.size();
        let cosets = CosetTransforms::new(&domain, 8, Fp::new(7));
        let intervals = IntervalExtension::new(&domain, &cosets);
        for count in 1..=5 {
            for gap in [0, 1, 3] {
                let mut trace = vec![Fp::TWO; n];
                for i in 0..count {
                    let end = n - i * (2 + gap);
                    trace[end - 2..end].fill([Fp::ONE, Fp::new(3), -Fp::TWO][i % 3]);
                }
                let mut actual = vec![Fp::ZERO; n * 8];
                assert_eq!(intervals.try_extend(&trace, &mut actual), count <= 4);
                if count <= 4 {
                    domain.inverse(&mut trace);
                    let mut expected = vec![Fp::ZERO; n * 8];
                    cosets.extend_into(&trace, &mut expected);
                    assert_eq!(actual, expected);
                }
            }
        }
    }

    #[test]
    fn twisted_coset_transforms_match_natural_order_evaluation() {
        let mut state = 17_u64;
        for log_n in [1, 2, 3, 6, 13] {
            let domain = Domain::new(log_n);
            let n = domain.size();
            let dense: Vec<_> = (0..n)
                .map(|_| {
                    state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
                    Fp::new(state)
                })
                .collect();
            let mut highest = vec![Fp::ZERO; n];
            highest[n - 1] = -Fp::ONE;
            let mut constant = vec![Fp::ZERO; n];
            constant[0] = Fp::new(73);
            let edges = [Fp::ZERO, -Fp::ONE, Fp::new(1 << 32), Fp::ONE];
            let alternating: Vec<_> = edges.into_iter().cycle().take(n).collect();
            for (blowup, shift) in [(1usize, Fp::ONE), (2, Fp::new(17)), (8, Fp::new(7))] {
                let root = Fp::two_adic_generator(log_n + blowup.trailing_zeros());
                let plan = CosetTransforms::new(&domain, blowup, shift);
                for coeffs in [&dense, &highest, &constant, &alternating] {
                    let mut full = vec![Fp::ZERO; n * blowup];
                    plan.extend_into(coeffs, &mut full);
                    for (j, values) in full.chunks_exact(n).enumerate() {
                        let x0 = shift * root.pow(j as u64);
                        let mut single = vec![Fp::ZERO; n];
                        plan.evaluate_coset_into(j, coeffs, &mut single);
                        assert_eq!(values, single.as_slice());
                        let mut old = coeffs.to_vec();
                        domain.forward_on_coset(&mut old, x0);
                        assert_eq!(values, old.as_slice());
                        for k in (0..n).step_by(if n > 64 { 997 } else { 1 }) {
                            assert_eq!(values[k], naive_eval(coeffs, x0 * domain.element(k)));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn barycentric_weights_match_the_pointwise_fraction() {
        for log_n in [1, 3, 6] {
            let domain = Domain::new(log_n);
            let n = domain.size();
            for z in [
                Fp4::ZERO,
                Fp4::from_base(Fp::new(7)),
                Fp4([Fp::new(2), Fp::new(3), Fp::new(5), Fp::new(7)]),
            ] {
                let weights = barycentric_weights(&domain, z);
                let scale =
                    (z.pow(n as u64) - Fp4::ONE).mul_base(Fp::new(n as u64).inverse().unwrap());
                for (k, weight) in weights.iter().enumerate() {
                    let root = domain.generator().pow(k as u64);
                    let inverse = (z - Fp4::from_base(root)).inverse().unwrap();
                    assert_eq!(*weight, (inverse * scale).mul_base(root));
                }
            }
        }
    }

    #[test]
    #[should_panic(expected = "evaluation point lies in the trace domain")]
    fn barycentric_rejects_a_nontrivial_subgroup_point() {
        let domain = Domain::new(4);
        let _ = barycentric_weights(&domain, Fp4::from_base(domain.element(3)));
    }

    #[test]
    fn barycentric_matches_horner() {
        let domain = Domain::new(5);
        let coefficients: Vec<Fp> = (0..32u64).map(|i| Fp::new(i * 977 + 13)).collect();
        let mut values = coefficients.clone();
        domain.forward(&mut values);
        let z = Fp4([Fp::new(3), Fp::new(1), Fp::new(4), Fp::new(1)]);
        let weights = barycentric_weights(&domain, z);
        assert_eq!(
            evaluate_with_weights(&values, &weights),
            evaluate_coefficients(&coefficients, z)
        );
    }
}
