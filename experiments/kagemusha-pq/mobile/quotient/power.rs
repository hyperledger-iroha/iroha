//! Standalone finite-field checks for the padded four-slice power tensor.
//! Deterministic synthetic vectors only. No proof or commitment is verified.
//! Run with rustc --test -O --edition 2024 -C overflow-checks=yes power.rs
//! and execute the resulting binary with --test-threads=1 --nocapture.
use std::ops::{Add, Mul, Neg, Sub};

const P: u64 = 0xffff_ffff_0000_0001;
const N: usize = 1 << 20;
const WIDTH: usize = 2 * N;
const M: usize = N + 3;
const DELTA: usize = WIDTH - M;
const _: () = assert!(WIDTH == 1 << 21 && M + DELTA == WIDTH && N + 8 <= WIDTH);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct E(u64, u64);
const ZERO: E = E(0, 0);
const ONE: E = E(1, 0);

fn reduce(n: u128) -> u64 {
    (n % u128::from(P)) as u64
}
fn sub(a: u64, b: u64) -> u64 {
    if a >= b { a - b } else { P - (b - a) }
}
impl Add for E {
    type Output = Self;
    fn add(self, b: Self) -> Self {
        E(
            reduce(u128::from(self.0) + u128::from(b.0)),
            reduce(u128::from(self.1) + u128::from(b.1)),
        )
    }
}
impl Sub for E {
    type Output = Self;
    fn sub(self, b: Self) -> Self {
        E(sub(self.0, b.0), sub(self.1, b.1))
    }
}
impl Neg for E {
    type Output = Self;
    fn neg(self) -> Self {
        ZERO - self
    }
}
impl Mul for E {
    type Output = Self;
    fn mul(self, b: Self) -> Self {
        // Reduce 64-by-64 products before addition to stay within u128.
        let p = |x: u64, y: u64| u128::from(reduce(u128::from(x) * u128::from(y)));
        E(
            reduce(p(self.0, b.0) + 7 * p(self.1, b.1)),
            reduce(p(self.0, b.1) + p(self.1, b.0)),
        )
    }
}
impl E {
    fn pow(mut self, mut k: usize) -> Self {
        let mut r = ONE;
        while k > 0 {
            if k & 1 == 1 {
                r = r * self;
            }
            k >>= 1;
            self = self * self;
        }
        r
    }
}

// A fixed public sequence, for exercising both limbs, including values near P.
struct Sequence(u64);
impl Sequence {
    fn base(&mut self) -> u64 {
        self.0 = reduce(u128::from(self.0) * 6364136223846793005u128 + 1442695040888963407u128);
        self.0
    }
    fn word(&mut self) -> E {
        E(self.base(), self.base())
    }
}
fn horner(a: &[E], t: E) -> E {
    a.iter().rev().fold(ZERO, |s, &x| s * t + x)
}

// Materialize the Boolean products independently of the split algorithm.
// Bit zero chooses the low member of the first adjacent pair.
fn weights(r: &[E]) -> Vec<E> {
    let mut q = vec![ONE];
    for &u in r {
        let len = q.len();
        q.resize(len * 2, ZERO);
        for j in 0..len {
            q[j + len] = q[j] * u;
            q[j] = q[j] * (ONE - u);
        }
    }
    q
}

// Form F(T) * ∏(r_i+(1-r_i)T^(2^i)) in coefficient order.
// This route does not use the table of public weights or any evaluation point.
fn from_factors(mut a: Vec<E>, r: &[E]) -> Vec<E> {
    for (i, &u) in r.iter().enumerate() {
        let shift = 1usize << i;
        let end = a.len();
        a.resize(end + shift, ZERO);
        for j in (0..end).rev() {
            let v = a[j];
            let low = v * u;
            a[j + shift] = a[j + shift] + (v - low);
            a[j] = low;
        }
    }
    a
}
fn literal(a: &[E], b: &[E]) -> Vec<E> {
    let mut out = vec![ZERO; a.len() + b.len() - 1];
    for (i, &x) in a.iter().enumerate() {
        for (j, &y) in b.iter().enumerate() {
            out[i + j] = out[i + j] + x * y;
        }
    }
    out
}

// Four contiguous width-W slices [F,C,A',B']. Quotient by t^W is
// deliberately absent. The first outer axis contributes t^(W+1).
fn tensor(f: &[E], product: &[E], w: usize) -> Vec<E> {
    let m = w / 2 + 3;
    let delta = w - m;
    assert_eq!(product.len(), 2 * m + 1);
    let mut x = vec![ZERO; 4 * w];
    x[..f.len()].copy_from_slice(f);
    x[2 * w + delta..3 * w].copy_from_slice(&product[..m]);
    x[3 * w..3 * w + m].copy_from_slice(&product[m + 1..]);
    x
}

// Coefficient extraction directly from all four slices. H[k] multiplies
// the entry of F + T^(W+1)C at index W-k. A' has length W, so index W
// is zero. The first coefficient of B' occurs at W+1.
fn pivot(data: &[E], h: &[E]) -> E {
    let w = h.len();
    assert_eq!(data.len(), 4 * w);
    let mut v = ZERO;
    for (k, &u) in h.iter().enumerate() {
        let j = w - k;
        if j < w {
            v = v + u * data[j];
        }
    }
    v
}

// In-place dense contraction. Only the first leaf has not yet been
// consumed at the end. The axes are not normalized as probabilities.
fn fold(data: &[E], h_t: E, t: E) -> E {
    let w = data.len() / 4;
    assert!(w.is_power_of_two() && data.len() == 4 * w);
    let mut work = data.to_vec();
    let mut step = t;
    let mut len = 4 * w;
    for _ in 0..w.ilog2() {
        for j in 0..len / 2 {
            work[j] = work[2 * j] + step * work[2 * j + 1];
        }
        len /= 2;
        step = step * step;
    }
    assert_eq!(len, 4);
    assert_eq!(step, t.pow(w));
    let shift = step * t;
    let left = work[0] + shift * work[1];
    let right = work[2] + shift * work[3];
    h_t * left - right
}

fn residual(data: &[E], h: &[E], t: E, y: E) -> E {
    let w = h.len();
    let shift = t.pow(w + 1);
    let at = |i: usize| horner(&data[i * w..(i + 1) * w], t);
    let value = horner(h, t);
    let independent = value * (at(0) + shift * at(1)) - at(2) - shift * at(3);
    let folded = fold(data, value, t);
    assert_eq!(folded, independent);
    folded - y * t.pow(w)
}

fn padded(n: usize, rng: &mut Sequence) -> Vec<E> {
    let mut f = vec![ZERO; n + 8];
    for x in &mut f {
        *x = E(rng.base(), 0);
    }
    f
}

#[test]
fn boundary_arithmetic_and_tensor_axes() {
    let a = E(P - 1, P - 1);
    let b = E(P - 1, 1);
    assert_eq!(a * b, E(P - 6, 0));
    assert_eq!(a * a, E(8, 2));
    assert_eq!(a + E(1, 1), ZERO);
    assert_eq!(a - E(1, 1), E(P - 2, P - 2));
    let w = 32;
    let mut data = vec![ZERO; 4 * w];
    let t = E(357, 128);
    let h = E(753, 99);
    for i in 0..4 * w {
        data[i] = ONE;
        let shift = if i / w % 2 == 1 { w + 1 } else { 0 };
        let outer = if i < 2 * w { h } else { -ONE };
        assert_eq!(fold(&data, h, t), outer * t.pow(i % w + shift));
        data[i] = ZERO;
    }
}

// Check *every* coefficient of the trial polynomial for arbitrary C,
// without the structural constraints on F, A' and B' used by the prover.
#[test]
fn direct_convolution_and_unrestricted_pivot() {
    let mut rng = Sequence(221292);
    for d in 3..=8 {
        let n = 1 << d;
        let w = 2 * n;
        let delta = n - 3;
        let point: Vec<_> = (0..d).map(|_| rng.word()).collect();
        let q = weights(&point);
        let g: Vec<_> = q.iter().rev().copied().collect();
        let mut h = vec![ZERO; w];
        h[delta..delta + n].copy_from_slice(&g);
        let f = padded(n, &mut rng);
        assert_eq!(from_factors(f.clone(), &point), literal(&f, &g));
        let data: Vec<_> = (0..4 * w).map(|_| rng.word()).collect();
        let mut source = vec![ZERO; 2 * w + 1];
        source[..w].copy_from_slice(&data[..w]);
        source[w + 1..].copy_from_slice(&data[w..2 * w]);
        let mut all = literal(&h, &source);
        for i in 0..w {
            all[i] = all[i] - data[2 * w + i];
            all[w + 1 + i] = all[w + 1 + i] - data[3 * w + i];
        }
        let expected = q
            .iter()
            .enumerate()
            .fold(ZERO, |s, (j, &v)| s + v * data[j + 4]);
        assert_eq!(all[w], expected);
        assert_eq!(pivot(&data, &h), expected);
        let y = rng.word();
        all[w] = all[w] - y;
        for t in [rng.word(), rng.word()] {
            assert_eq!(residual(&data, &h, t, y), horner(&all, t));
        }
    }
}

// Independent full-scale test. A degree-three C may be absorbed exactly
// in B' because deg H = W-4. For arbitrary dense C we also verify the
// expected nonzero residual without drawing conclusions from the pivot alone.
#[test]
fn full_two_points_and_nonzero_c() {
    let mut rng = Sequence(98553723);
    let point: [E; 20] = std::array::from_fn(|_| rng.word());
    let q = weights(&point);
    assert_eq!(q.len(), N);
    let f = padded(N, &mut rng);
    let y = q
        .iter()
        .enumerate()
        .fold(ZERO, |s, (j, &v)| s + v * f[j + 4]);
    let p = from_factors(f.clone(), &point);
    assert_eq!(p[M], y);
    let mut h = vec![ZERO; WIDTH];
    for (j, &x) in q.iter().enumerate() {
        h[DELTA + N - 1 - j] = x;
    }
    assert_ne!(h[WIDTH - 4], ZERO);
    let mut data = tensor(&f, &p, WIDTH);
    drop(p);
    assert_eq!(pivot(&data, &h), y);
    let points = [rng.word(), rng.word()];
    assert_ne!(points[0].0, points[1].0);
    assert!(points.iter().all(|t| t.1 != 0));
    for t in points {
        let mut product = t.pow(DELTA);
        let mut power = t;
        for &v in &point {
            product = product * (v + (ONE - v) * power);
            power = power * power;
        }
        assert_eq!(product, horner(&h, t));
        assert_eq!(residual(&data, &h, t, y), ZERO);
        assert_ne!(t.pow(WIDTH), ZERO);
    }
    eprintln!(
        "width={WIDTH} total={} low_axes=21 outer_axes=2 points=2 honest=ok",
        data.len()
    );

    let c: [E; 4] = std::array::from_fn(|_| rng.word());
    data[WIDTH..WIDTH + 4].copy_from_slice(&c);
    for j in 0..4 {
        for i in DELTA..DELTA + N {
            let k = 3 * WIDTH + i + j;
            data[k] = data[k] + h[i] * c[j];
        }
    }
    assert_eq!(pivot(&data, &h), y);
    for t in points {
        assert_eq!(residual(&data, &h, t, y), ZERO);
        assert_eq!(residual(&data, &h, t, y + ONE), -t.pow(WIDTH));
    }
    eprintln!("degree_three_c=true corrected_b=true pivot_recovered=true changed_y_checked=true");
    // Add a second arbitrary dense C contribution with B' held fixed.
    let added: Vec<_> = (0..WIDTH).map(|_| rng.word()).collect();
    for j in 0..WIDTH {
        data[WIDTH + j] = data[WIDTH + j] + added[j];
    }
    assert_eq!(pivot(&data, &h), y);
    for t in points {
        let expected = t.pow(WIDTH + 1) * horner(&h, t) * horner(&added, t);
        assert_ne!(expected, ZERO);
        assert_eq!(residual(&data, &h, t, y), expected);
    }
    eprintln!("dense_c=true pivot_recovered=true dense_residual=ok");
}
