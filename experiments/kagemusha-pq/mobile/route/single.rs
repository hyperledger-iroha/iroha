//! Reverse-polynomial reduction of the full weighted sum to a single point.
//! The reader gets a blinded seal of two halves, never their coefficients.
//! TODO: prove the five-polynomial linear evaluation under all three seals.
use super::*;
const DOMAIN: &[u8] = b"KP/ROUTE/AT-Z/1";
const TABLE: &[u8] = b"KP/ROUTE/CROSS-PQ/1";
const PAD: usize = shift::START + 32;

// The entry for P is the constant -1 and needs no register.
pub(super) const COUNT: usize = 6;
type QueryWords = [Q; COUNT];

fn challenge(binding: &[F; 8], prior: [Q; 6], seal: &[F; 8]) -> Q {
    let mut fs = Fs::new();
    for &x in DOMAIN {
        fs.observe_element(F::from_canonical_u8(x));
    }
    fs.observe_elements(binding);
    for x in prior {
        fs.observe_elements(&x.0);
    }
    fs.observe_elements(seal);
    QuarticExtension(from_fn(|_| fs.get_challenge()))
}

// H_m = z^(m-1) + z^(m-2)t + ... + t^(m-1). This works even when
// z = t. Appending a 1 bit to the length contributes the last power.
fn geom(z: Q, t: Q, m: usize) -> Q {
    let mut h = Q::ZERO;
    let mut p = Q::ONE;
    let mut r = Q::ONE;
    for i in (0..=BITS).rev() {
        h *= p + r;
        p *= p;
        r *= r;
        if (m >> i) & 1 == 1 {
            h = h * z + r;
            p *= z;
            r *= t;
        }
    }
    h
}

fn reverse<const M: usize>(rows: &[[Q; M]], z: Q) -> [Q; M] {
    rows.iter()
        .fold([Q::ZERO; M], |h, x| from_fn(|i| h[i] * z + x[i]))
}

// Contract two small rank tables at z and z^1024. The seven short
// intervals and the prefix use a separate geometric calculation.
fn weights(joint: &Joint, rule: span::Rule, z: Q) -> [Q; 3] {
    let stride = z.exp_u64(SIDE as u64);
    let left = reverse(&joint.early.left, stride);
    let right = reverse(&joint.early.right, z);
    let late = reverse(&joint.late_left, stride);
    let mut early: Q = (0..4).map(|i| left[i] * right[i]).sum();
    let u: Q = (0..3).map(|i| late[i] * right[i]).sum();
    let panel = (shift::START..shift::END).fold(Q::ZERO, |x, j| {
        x * z + joint.at(0, j) - joint.early.weight(j)
    });
    early += panel * z.exp_u64((LEN - shift::END) as u64);
    let t = rule.t;
    let prefix = |m: usize| geom(z, t, m) * z.exp_u64((LEN - m) as u64);
    let mut gaps = prefix(LEN) - prefix(rule.occupied + span::BELOW);
    for (a, b) in span::RUNS {
        gaps -= prefix(b) - prefix(a);
    }
    let end = rule.eta * t.exp_u64(LEN as u64);
    [
        early + rule.eta * gaps - end * t * z.exp_u64((LEN - 1 - PAD) as u64),
        u + end * t * z.exp_u64((LEN - 1) as u64),
        joint.rho * u + end,
    ]
}

pub(super) fn read(
    joint: &Joint,
    rule: span::Rule,
    binding: &[F; 8],
    sigma: Q,
    weight: Q,
    seal: &[F; 8],
) -> QueryWords {
    let z = challenge(
        binding,
        [joint.rho, sigma, rule.t, rule.eta, joint.target, weight],
        seal,
    );
    let [a, u, v] = weights(joint, rule, z);
    let zn = z.exp_u64(LEN as u64);
    [z, z * a, z * u, z * v, -z * zn, zn * joint.target]
}

// Use the same rank-three site powers as the two late polynomials,
// without inversions or normalization by a geometric denominator.
// Each low-bit branch contributes z^(2^i) and each high branch one.
// Keep an independent fixed path for the reserved 64-entry panel.
pub(super) struct Circuit<'a> {
    pub(super) point: &'a [X; BITS],
    pub(super) sites: [Wide; 3],
    pub(super) head: [Wide; 8],
    pub(super) tail: [Wide; 16],
    pub(super) pads: [Wide; 8],
    pub(super) a: [Wide; 3],
    pub(super) beta: [Wide; 3],
    pub(super) occupied: usize,
}
impl Circuit<'_> {
    fn panel(&self, b: &mut B, z: Wide, p: &[Wide; BITS]) -> Wide {
        let h = self
            .head
            .into_iter()
            .reduce(|x, y| x.mul(b, p[1]).plus(b, y))
            .unwrap();
        let low = Wide(b.constant_extension(OMEGA), b.zero_extension());
        let pair = z.plus(b, low);
        let h = h.mul(b, pair).mul(b, p[4]);
        let tail = self
            .tail
            .into_iter()
            .reduce(|x, y| x.mul(b, z).plus(b, y))
            .unwrap();
        let first = h.plus(b, tail).mul(b, p[5]);
        let pads = self
            .pads
            .into_iter()
            .reduce(|x, y| x.mul(b, z).plus(b, y))
            .unwrap();
        let last = pads.mul(b, p[3]).mul(b, p[4]);
        first.plus(b, last)
    }
    pub(super) fn constrain(
        &self,
        b: &mut B,
        binding: &[Target; 8],
        prior: [Wide; 6],
        seal: &[Target; 8],
        out: &mut Vec<Target>,
    ) {
        let mut fs = RecursiveChallenger::<F, H, 2>::new(b);
        for &x in DOMAIN {
            fs.observe_element(b.constant(F::from_canonical_u8(x)));
        }
        fs.observe_elements(binding);
        let mut words = Vec::with_capacity(24);
        for x in prior {
            x.push(&mut words);
        }
        fs.observe_elements(&words);
        fs.observe_elements(seal);
        let [a, c, d, e] = from_fn(|_| fs.get_challenge(b));
        let z = Wide(ExtensionTarget([a, d]), ExtensionTarget([c, e]));
        let [rho, sigma, t, eta, target, _] = prior;
        let zero = b.zero_extension();
        let one = b.one_extension();
        let unit = Wide(one, zero);
        let blank = Wide(zero, zero);
        let mut zn = z;
        let zp = from_fn(|_| {
            let q = zn;
            zn = q.mul(b, q);
            q
        });
        let mut data = [[(blank, blank); 3]; BITS];
        let mut powers = self.sites;
        let mut prefix = self.beta;
        for (i, &r) in self.point.iter().enumerate() {
            let inv = b.sub_extension(one, r);
            for j in 0..3 {
                let carry = prefix[j].scale(b, inv);
                data[i][j] = (powers[j], carry);
                if i + 1 < BITS {
                    let next = carry.mul(b, powers[j]);
                    prefix[j] = prefix[j].scale(b, r).plus(b, next);
                    powers[j] = powers[j].mul(b, powers[j]);
                }
            }
        }
        let mut g = unit;
        let mut high = one;
        let mut lanes = self.a;
        let mut pinned = self.a;
        let mut late = self.a;
        for i in (0..BITS).rev() {
            let r = self.point[i];
            let inv = b.sub_extension(one, r);
            for j in 0..3 {
                let (power, carry) = data[i][j];
                let factor = power.plus(b, zp[i]);
                let add = carry.mul(b, g);
                lanes[j] = lanes[j].mul(b, factor).plus(b, add);
                late[j] = late[j].mul(b, factor);
                if i > 6 {
                    let base = pinned[j].mul(b, power);
                    pinned[j] = carry.mac(b, high, base);
                }
            }
            let add = zp[i].scale(b, inv);
            let factor = Wide(r, zero).plus(b, add);
            g = g.mul(b, factor);
            if i > 6 {
                high = b.mul_extension(high, r);
            } else if i == 6 {
                high = b.mul_extension(high, inv);
                let term = zp[6].scale(b, high);
                g = g.minus(b, term);
                for j in 0..3 {
                    let term = zp[6].mul(b, pinned[j]);
                    lanes[j] = lanes[j].minus(b, term);
                }
            }
        }
        let panel = self.panel(b, z, &zp).mul(b, zp[6]);
        let y = lanes
            .into_iter()
            .fold(g, |x, y| x.plus(b, y))
            .plus(b, panel);
        let u = late
            .into_iter()
            .fold(blank, |x, y| x.plus(b, y))
            .mul(b, sigma);
        let mut full = unit;
        let mut tn = t;
        let mut first = unit;
        let mut pad = unit;
        let data = from_fn(|i| {
            let row = [zp[i], tn, full.mul(b, zp[i])];
            let factor = zp[i].plus(b, tn);
            full = full.mul(b, factor);
            first = first.mul(b, zp[i]);
            if (PAD >> i) & 1 == 0 {
                pad = pad.mul(b, zp[i]);
            }
            tn = tn.mul(b, tn);
            row
        });
        let live = span::prefix(b, &data, self.occupied + span::BELOW, true);
        let mut gaps = full.minus(b, live);
        for (a, c) in span::RUNS {
            let start = span::prefix(b, &data, a, false);
            let end = if c == LEN {
                full
            } else {
                span::prefix(b, &data, c, false)
            };
            let run = end.minus(b, start);
            gaps = gaps.minus(b, run);
        }
        let last = eta.mul(b, tn);
        let at_zero = last.mul(b, t);
        let gap = gaps.mul(b, eta);
        let minus = at_zero.mul(b, pad);
        let a = y.plus(b, gap).minus(b, minus);
        let extra = at_zero.mul(b, first);
        let left = u.plus(b, extra);
        let right = u.mul(b, rho).plus(b, last);
        let neg = blank.minus(b, zn).mul(b, z);
        for x in [
            z,
            z.mul(b, a),
            z.mul(b, left),
            z.mul(b, right),
            neg,
            zn.mul(b, target),
        ] {
            x.push(out);
        }
    }
}

// Forward DIF and inverse DIT use the same bit-reversed frequency order.
// Twiddles are in the base field. The only large private allocations are
// the reusable input and the spectrum, which becomes the final product.
struct Buffer(Vec<Q>);
impl Drop for Buffer {
    fn drop(&mut self) {
        for x in &mut self.0 {
            for a in &mut x.0 {
                a.0.zeroize();
            }
        }
    }
}
fn twiddle(x: Q, t: F) -> Q {
    QuarticExtension(x.0.map(|v| v * t))
}
fn roots(n: usize) -> Vec<F> {
    assert!(n.is_power_of_two() && (2..=2 * LEN).contains(&n));
    let r = F::primitive_root_of_unity(n.trailing_zeros() as usize);
    let mut omega = vec![F::ZERO; n / 2];
    omega.par_chunks_mut(4096).enumerate().for_each(|(i, row)| {
        let mut x = r.exp_u64((4096 * i) as u64);
        for a in row {
            *a = x;
            x *= r;
        }
    });
    omega
}
fn transform(x: &mut [Q], omega: &[F], inverse: bool) {
    let n = x.len();
    assert!(n.is_power_of_two() && omega.len() * 2 == n);
    let bits = n.trailing_zeros();
    for level in 0..bits {
        let h = 1usize << if inverse { level } else { bits - 1 - level };
        let step = n / (2 * h);
        x.par_chunks_exact_mut(2 * h).for_each(|row| {
            let (a, b) = row.split_at_mut(h);
            let pass = |offset: usize, l: &mut [Q], r: &mut [Q]| {
                for (i, (p, q)) in l.iter_mut().zip(r).enumerate() {
                    let k = (offset + i) * step;
                    if inverse {
                        let t = if k == 0 {
                            F::ONE
                        } else {
                            -omega[omega.len() - k]
                        };
                        let old = *p;
                        let y = twiddle(*q, t);
                        *p = old + y;
                        *q = old - y;
                    } else {
                        let y = *p - *q;
                        *p += *q;
                        *q = twiddle(y, omega[k]);
                    }
                }
            };
            if h >= 16384 {
                a.par_chunks_mut(4096)
                    .zip(b.par_chunks_mut(4096))
                    .enumerate()
                    .for_each(|(i, (x, y))| pass(i * 4096, x, y));
            } else {
                pass(0, a, b);
            }
        });
    }
    if inverse {
        let scale = F::from_canonical_usize(n).inverse();
        x.par_iter_mut().for_each(|v| *v = twiddle(*v, scale));
    }
}
struct Convolution {
    spectrum: Buffer,
    left: Buffer,
    right: Vec<Q>,
    omega: Vec<F>,
}
impl Convolution {
    fn new(n: usize) -> Self {
        let omega = roots(2 * n);
        Self {
            spectrum: Buffer(vec![Q::ZERO; 2 * n]),
            left: Buffer(vec![Q::ZERO; 2 * n]),
            right: vec![Q::ZERO; 2 * n],
            omega,
        }
    }
    fn accumulate(&mut self) {
        let n = self.omega.len();
        self.left.0[n..].fill(Q::ZERO);
        self.right[n..].fill(Q::ZERO);
        rayon::join(
            || transform(&mut self.left.0, &self.omega, false),
            || transform(&mut self.right, &self.omega, false),
        );
        self.spectrum
            .0
            .par_iter_mut()
            .zip(self.left.0.par_iter())
            .zip(self.right.par_iter())
            .for_each(|((out, &l), &r)| *out += l * r);
    }
    fn finish(mut self) -> Buffer {
        transform(&mut self.spectrum.0, &self.omega, true);
        self.spectrum
    }
}
// The buffer holds C/X. Supply the low zero explicitly and retain the
// final spare cell as the checked high zero.
fn halves(poly: &[Q], target: Q) -> Result<(&[Q], &[Q])> {
    ensure!(
        poly.len() >= 2 && poly.len().is_power_of_two(),
        "product length"
    );
    let n = poly.len() / 2;
    ensure!(
        poly[n - 1] == target && poly[2 * n - 1] == Q::ZERO,
        "weighted pivot or high endpoint"
    );
    Ok((&poly[..n - 1], &poly[n..]))
}
fn hash(p: &[Q], q: &[Q], salt: &[u8; 32]) -> [F; 8] {
    assert_eq!((p.len(), q.len()), (LEN - 1, LEN));
    let mut h = Sha384::new();
    h.update(TABLE);
    h.update(salt);
    h.update((LEN as u64).to_le_bytes());
    for v in std::iter::once(&Q::ZERO).chain(p).chain(q) {
        for limb in v.0 {
            h.update(limb.to_canonical_u64().to_le_bytes());
        }
    }
    limbs(h)
}
fn horner(values: &[Q], z: Q) -> Q {
    values.iter().rev().fold(Q::ZERO, |s, &x| s * z + x)
}
fn at(secret: &Secret, late: [&[E]; 2], block: usize, j: usize) -> Q {
    if block > 0 {
        return embed(late[block - 1][j]);
    }
    let word = match j.checked_sub(shift::START) {
        Some(i @ 0..29) => secret.coins[i],
        Some(i @ 32..40) => secret.pads[i - 32],
        _ => secret.encoded.0[j],
    };
    Q::from(word)
}
fn identity([_, a, b, c, d, rhs]: QueryWords, opened: &[Q]) -> bool {
    opened.len() == 5
        && a * opened[0] + b * opened[1] + c * opened[2] - opened[3] + d * opened[4] == rhs
}
pub(super) fn prove(
    joint: &Joint,
    rule: span::Rule,
    binding: &[F; 8],
    sigma: Q,
    weight: Q,
    secret: &Secret,
    late: [&[E]; 2],
) -> Result<([F; 8], QueryWords)> {
    let start = Instant::now();
    let mut fft = Convolution::new(LEN);
    let end = rule.eta * rule.t.exp_u64(LEN as u64);
    for (block, channel) in [0, 2, 3].into_iter().enumerate() {
        fft.left.0[..LEN]
            .par_iter_mut()
            .enumerate()
            .for_each(|(j, x)| *x = at(secret, late, block, j));
        fft.right[..LEN]
            .par_chunks_mut(SIDE)
            .enumerate()
            .for_each(|(i, row)| {
                let first = LEN - (i + 1) * SIDE;
                let mut power = rule.eta * rule.t.exp_u64(first as u64);
                for (k, w) in row.iter_mut().rev().enumerate() {
                    let j = first + k;
                    let mut a = [Q::ZERO; 4];
                    rule.adjust(j, power, end, &mut a);
                    *w = joint.at(channel, j) + a[channel];
                    power *= rule.t;
                }
            });
        fft.accumulate();
    }
    let product = fft.finish();
    let (p, q) = halves(&product.0, joint.target)?;
    let conv_us = start.elapsed().as_micros();
    let mut salt = Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *salt).map_err(|_| anyhow::anyhow!("diagonal entropy"))?;
    let blind = hiding::Blind::sample()?;
    let seal = blind.seal(hiding::Role::Diagonal, hash(p, q, &salt));
    let point = read(joint, rule, binding, sigma, weight, &seal);
    let z = point[0];
    // Independent Horner pass. None of the five private answers leave.
    let mut opened = Buffer(vec![Q::ZERO; 5]);
    opened.0[..3]
        .par_iter_mut()
        .enumerate()
        .for_each(|(block, x)| {
            *x = (0..LEN)
                .rev()
                .fold(Q::ZERO, |sum, j| sum * z + at(secret, late, block, j));
        });
    opened.0[3] = z * horner(p, z);
    opened.0[4] = horner(q, z);
    ensure!(identity(point, &opened.0), "single point mismatch");
    blind.check(hiding::Role::Diagonal, hash(p, q, &salt), seal)?;
    eprintln!(
        "single_private terms={} n={LEN} conv_us={conv_us} checked_us={} halves_seal_bytes=48 values_sent=0 authenticated=false",
        3 * LEN,
        start.elapsed().as_micros()
    );
    Ok((seal, point))
}

#[test]
fn convolution_matches_direct_products_and_mixed_dot() -> Result<()> {
    for n in [1, 2, 4, 16, 128] {
        let mut fft = Convolution::new(n);
        let mut want = vec![Q::ZERO; 2 * n];
        let mut target = Q::ZERO;
        for r in 0..3 {
            for i in 0..n {
                let x = scalar(i + 1 + r) * scalar(i * 5 + 3);
                fft.left.0[i] = x;
                for j in 0..n {
                    let w = scalar(7 + 2 * j + r) * scalar(4 + r);
                    fft.right[n - 1 - j] = w;
                    want[i + n - 1 - j] += x * w;
                    if i == j {
                        target += x * w;
                    }
                }
            }
            fft.accumulate();
        }
        let mut actual = fft.finish();
        ensure!(actual.0 == want);
        let (p, q) = halves(&actual.0, target)?;
        for z in [Q::ZERO, Q::ONE, -Q::ONE, scalar(8)] {
            let zn = z.exp_u64(n as u64);
            ensure!(z * horner(&want, z) == z * horner(p, z) + zn * (target + z * horner(q, z)));
        }
        ensure!(halves(&actual.0, target + Q::ONE).is_err());
        actual.0[2 * n - 1] = Q::ONE;
        ensure!(halves(&actual.0, target).is_err());
    }
    ensure!(halves(&[], Q::ZERO).is_err());
    Ok(())
}
#[test]
fn geometric_polynomial_at_singular_points() -> Result<()> {
    for z in [Q::ZERO, Q::ONE, -Q::ONE, scalar(3)] {
        for t in [Q::ZERO, z, Q::ONE, scalar(3)] {
            let mut h = Q::ZERO;
            let mut p = Q::ONE;
            for n in 0..=129 {
                ensure!(geom(z, t, n) == h);
                h = h * z + p;
                p *= t;
            }
        }
    }
    let prior = [scalar(9); 6];
    let binding = [F::ONE; 8];
    let seal = [F::TWO; 8];
    let z = challenge(&binding, prior, &seal);
    for i in 0..8 {
        let mut a = seal;
        a[i] += F::ONE;
        ensure!(challenge(&binding, prior, &a) != z);
        let mut b = binding;
        b[i] += F::ONE;
        ensure!(challenge(&b, prior, &seal) != z);
    }
    for i in 0..24 {
        let mut x = prior;
        x[i / 4].0[i % 4] += F::ONE;
        ensure!(challenge(&binding, x, &seal) != z);
    }
    let point = [z, Q::ONE, Q::TWO, scalar(3), scalar(4), Q::ZERO];
    let mut x = [Q::ZERO; 5];
    ensure!(identity(point, &x));
    for i in 0..5 {
        x[i] = Q::ONE;
        ensure!(!identity(point, &x));
        x[i] = Q::ZERO;
    }
    ensure!(!identity(point, &x[..4]));
    Ok(())
}
