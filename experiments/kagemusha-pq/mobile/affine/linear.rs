//! One affine test for the two PLONK equations and ten normalized tensor rows.
//! Products and quotient chunks stay in the committed polynomials. Both parent
//! slots and native verification instantiate exactly this arithmetic program.
use super::circuit::{Ext, Transcript};
use super::*;
use crate::B;
use plonky2::iop::target::Target;

pub(super) const SENT: usize = 106;
pub(super) const OPEN: usize = SENT + 4;
pub(super) const LOCAL: usize = 126;
const BLOCKS: [(usize, usize); 5] = [(47, 53), (100, 10), (110, 16), (126, 2), (0, 47)];
const TAG: &[u8] = b"KP/AFFINE/TEN/1";
pub(super) trait Arithmetic {
    type T: Copy;
    fn constant(&mut self, f: F) -> Self::T;
    fn add(&mut self, a: Self::T, b: Self::T) -> Self::T;
    fn sub(&mut self, a: Self::T, b: Self::T) -> Self::T;
    fn mul(&mut self, a: Self::T, b: Self::T) -> Self::T;
    fn mac(&mut self, a: Self::T, b: Self::T, d: Self::T) -> Self::T;
    fn scale(&mut self, a: F, b: Self::T) -> Self::T;
    fn inverse(&mut self, x: Self::T) -> Result<Self::T>;
    fn eval(&mut self, w: &[Self::T], x: Self::T) -> Self::T;
    fn absorb(&mut self, y: &[Self::T]);
    fn sample(&mut self, n: usize) -> Vec<Self::T>;
    fn tag(&mut self);
}
impl Arithmetic for Fs {
    type T = E;
    fn constant(&mut self, f: F) -> E {
        E::from(f)
    }
    fn add(&mut self, a: E, b: E) -> E {
        a + b
    }
    fn sub(&mut self, a: E, b: E) -> E {
        a - b
    }
    fn mul(&mut self, a: E, b: E) -> E {
        a * b
    }
    fn mac(&mut self, a: E, b: E, d: E) -> E {
        a * b + d
    }
    fn scale(&mut self, a: F, b: E) -> E {
        E::from(a) * b
    }
    fn inverse(&mut self, x: E) -> Result<E> {
        ensure!(x != E::ZERO, "singular linearization");
        Ok(x.inverse())
    }
    fn eval(&mut self, w: &[E], x: E) -> E {
        w.iter().rev().fold(E::ZERO, |a, &b| a * x + b)
    }
    fn absorb(&mut self, y: &[E]) {
        self.observe_extension_elements::<2>(y);
    }
    fn sample(&mut self, n: usize) -> Vec<E> {
        self.get_n_extension_challenges::<2>(n)
    }
    fn tag(&mut self) {
        for &b in TAG {
            self.observe_element(F::from_canonical_u8(b));
        }
    }
}
pub(super) struct Recursive<'a>(pub &'a mut B, pub &'a mut Transcript);
impl Arithmetic for Recursive<'_> {
    type T = Ext;
    fn constant(&mut self, f: F) -> Ext {
        self.0.constant_extension(E::from(f))
    }
    fn add(&mut self, a: Ext, b: Ext) -> Ext {
        self.0.add_extension(a, b)
    }
    fn sub(&mut self, a: Ext, b: Ext) -> Ext {
        self.0.sub_extension(a, b)
    }
    fn mul(&mut self, a: Ext, b: Ext) -> Ext {
        self.0.mul_extension(a, b)
    }
    fn mac(&mut self, a: Ext, b: Ext, d: Ext) -> Ext {
        self.0.mul_add_extension(a, b, d)
    }
    fn scale(&mut self, a: F, b: Ext) -> Ext {
        self.0.mul_const_extension(a, b)
    }
    fn inverse(&mut self, x: Ext) -> Result<Ext> {
        Ok(self.0.inverse_extension(x))
    }
    fn eval(&mut self, w: &[Ext], x: Ext) -> Ext {
        plonky2::util::reducing::ReducingFactorTarget::new(x).reduce(w, self.0)
    }
    fn absorb(&mut self, y: &[Ext]) {
        self.1.observe_extension_elements(y);
    }
    fn sample(&mut self, n: usize) -> Vec<Ext> {
        self.1.get_n_extension_challenges(self.0, n)
    }
    fn tag(&mut self) {
        let words = TAG
            .iter()
            .copied()
            .map(F::from_canonical_u8)
            .collect::<Vec<_>>();
        self.1.observe_elements(&self.0.constants(&words));
    }
}
#[derive(Clone, Copy)]
pub(super) struct Coins<T> {
    pub z: T,
    pub next: T,
    pub zn: T,
    pub beta: [T; 2],
    pub gamma: [T; 2],
    pub alpha: [T; 2],
}
impl Coins<E> {
    pub fn native(z: E, b: &[F], g: &[F], a: &[F]) -> Self {
        let pair = |x: &[F]| [E::from(x[0]), E::from(x[1])];
        Self {
            z,
            next: shifted(z),
            zn: z.exp_power_of_2(15),
            beta: pair(b),
            gamma: pair(g),
            alpha: pair(a),
        }
    }
}
impl Coins<Ext> {
    pub fn recursive(builder: &mut B, z: Ext, b: &[Target], g: &[Target], a: &[Target]) -> Self {
        let mut pair = |x: &[Target]| [builder.convert_to_ext(x[0]), builder.convert_to_ext(x[1])];
        let (beta, gamma, alpha) = (pair(b), pair(g), pair(a));
        Self {
            z,
            next: builder.mul_const_extension(F::primitive_root_of_unity(15), z),
            zn: builder.exp_power_of_2_extension(z, 15),
            beta,
            gamma,
            alpha,
        }
    }
}

pub(super) struct Basis<T> {
    rows: Vec<Vec<T>>,
    l0: T,
    zh: T,
}
/// The two shifted product evaluations follow the 100 non-linear inputs.
/// Four projections of the hidden columns arrive only after all 10 sets of
/// coordinates are fixed. The quotient and product roots precede z.
pub(super) fn basis<T: Copy>(
    a: &mut impl Arithmetic<T = T>,
    k: Coins<T>,
    sent: &[T],
) -> Result<Basis<T>> {
    a.tag();
    a.absorb(&sent[..102]);
    let one = a.constant(F::ONE);
    let zh = a.sub(k.zn, one);
    let inv = a.inverse(zh)?;
    let first = a.sub(k.z, one);
    let second = a.sub(k.next, one);
    let normal = [a.mul(first, inv), a.mul(second, inv)];
    let den = a.scale(F::from_canonical_usize(N), first);
    let reciprocal = a.inverse(den)?;
    let l0 = a.mul(zh, reciprocal);
    let mut rows: Vec<Vec<T>> = Vec::with_capacity(10);
    for _ in 0..2 {
        for &(start, len) in &BLOCKS {
            let bits = len.next_power_of_two().ilog2() as usize;
            let coords = a.sample(bits);
            let mut row = vec![normal[usize::from(start == LOCAL)]];
            for x in coords.into_iter().rev() {
                let mut next = Vec::with_capacity(row.len() * 2);
                for v in row {
                    let high = a.mul(v, x);
                    next.push(a.sub(v, high));
                    if next.len() < len {
                        next.push(high);
                    }
                    if next.len() == len {
                        break;
                    }
                }
                row = next;
            }
            assert_eq!(row.len(), len);
            rows.push(row);
        }
    }
    for i in 0..5 {
        let left = a.mul(rows[i][0], rows[i + 5][1]);
        let right = a.mul(rows[i][1], rows[i + 5][0]);
        let det = a.sub(left, right);
        a.inverse(det)?;
    }
    Ok(Basis { rows, l0, zh })
}

impl Basis<E> {
    pub fn project(&self, raw: &[E]) -> [E; 10] {
        std::array::from_fn(|i| {
            let (j, n) = BLOCKS[i % 5];
            self.rows[i]
                .iter()
                .zip(&raw[j..j + n])
                .map(|(&w, &v)| w * v)
                .sum()
        })
    }
}
pub(super) struct Functional<T> {
    pub weights: [T; LOCAL],
    pub rhs: T,
    pub targets: [T; 10],
}

impl<T: Copy> Basis<T> {
    pub fn functional(
        &self,
        a: &mut impl Arithmetic<T = T>,
        common: &Common,
        k: Coins<T>,
        sent: &[T],
        gates: &[T],
    ) -> Result<Functional<T>> {
        assert_eq!(sent.len(), SENT);
        let zero = a.constant(F::ZERO);
        let mut targets = [zero; 10];
        for (i, row) in self.rows.iter().enumerate() {
            let (start, n) = BLOCKS[i % 5];
            if matches!(start, 100 | 110) {
                targets[i] = sent[102 + 2 * (i / 5) + usize::from(start == 110)];
            } else {
                let j = if start == 126 { 100 } else { start };
                for (&w, &v) in row.iter().zip(&sent[j..j + n]) {
                    targets[i] = a.mac(w, v, targets[i]);
                }
            }
        }
        a.absorb(&targets);
        // The six derived rows use explicitly checked evaluations. The
        // four remaining projection equations and both PLONK identities
        // have independent coefficients, sampled after the last claim.
        let mix = a.sample(SENT);
        let mut nz = a.constant(F::ONE);
        for &v in &mix {
            nz = a.mul(nz, v);
        }
        a.inverse(nz)?;
        let mut weights = [zero; LOCAL];
        weights[..100].copy_from_slice(&mix[..100]);
        let mut rhs = zero;
        for (&v, &r) in sent[..100].iter().zip(&mix) {
            rhs = a.mac(v, r, rhs);
        }
        for (j, i) in [1, 2, 6, 7].into_iter().enumerate() {
            let r = mix[100 + j];
            rhs = a.mac(targets[i], r, rhs);
            let start = BLOCKS[i % 5].0;
            for (dst, &v) in weights[start..].iter_mut().zip(&self.rows[i]) {
                *dst = a.mac(v, r, *dst);
            }
        }
        // In order: two L0 terms, then 5 chunks for each permutation,
        // then all gate constraints. No lookup terms in the pinned shape.
        let mut combined = [zero; 12];
        for i in 0..2 {
            let mut r = mix[104 + i];
            for dst in &mut combined {
                *dst = a.add(*dst, r);
                r = a.mul(r, k.alpha[i]);
            }
            let g = a.eval(gates, k.alpha[i]);
            let t = a.mul(g, r);
            rhs = a.sub(rhs, t);
            let mut q = a.mul(self.zh, mix[104 + i]);
            for dst in &mut weights[110 + i * 8..118 + i * 8] {
                *dst = a.sub(*dst, q);
                q = a.mul(q, k.zn);
            }
        }
        for i in 0..2 {
            let l = a.mul(self.l0, combined[i]);
            weights[100 + i] = a.add(weights[100 + i], l);
            rhs = a.add(rhs, l);
            for step in 0..5 {
                let r = combined[2 + 5 * i + step];
                let (mut num, mut den) = (r, r);
                for j in step * 8..step * 8 + 8 {
                    let wire = a.add(sent[47 + j], k.gamma[i]);
                    let id = a.scale(common.k_is[j], k.z);
                    let n = a.mac(id, k.beta[i], wire);
                    let d = a.mac(sent[7 + j], k.beta[i], wire);
                    num = a.mul(num, n);
                    den = a.mul(den, d);
                }
                let j = 102 + 4 * i + step;
                let previous = if step == 0 { 100 + i } else { j - 1 };
                weights[previous] = a.add(weights[previous], num);
                if step < 4 {
                    weights[j] = a.sub(weights[j], den);
                } else {
                    rhs = a.mac(den, sent[100 + i], rhs);
                }
            }
        }
        Ok(Functional {
            weights,
            rhs,
            targets,
        })
    }
}

impl<T: Copy> Functional<T> {
    /// For packed source P_g = sum_j X^j f_gj(X^4), the X^3 coefficient
    /// after reduction mod X^4-z is exactly sum_j w_gj f_gj(z).
    pub fn transpose(&self, zero: T) -> [[T; 4]; 40] {
        std::array::from_fn(|g| {
            let mut row = lanes(g).map(|lane| match lane {
                table::Lane::Value(i) => self.weights[i],
                _ => zero,
            });
            row.reverse();
            row
        })
    }
}
