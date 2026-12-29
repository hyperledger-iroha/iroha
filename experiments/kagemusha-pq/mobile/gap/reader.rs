//! Arithmetic for a two-point reduction over the quadratic Goldilocks extension.
//! The returned evaluations still need authentication against the same polynomials.
//! The reader checks public arithmetic only. It does not verify a payment.

use std::ops::{Add, Mul, Sub};

const P: u64 = 0xffff_ffff_0000_0001;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct F(u64);

impl F {
    const ZERO: Self = Self(0);
    const ONE: Self = Self(1);

    fn inverse(self) -> Result<Self, &'static str> {
        if self == Self::ZERO {
            return Err("zero denominator");
        }
        let mut value = Self::ONE;
        let mut power = self;
        let mut exponent = P - 2;
        while exponent > 0 {
            if exponent & 1 != 0 {
                value = value * power;
            }
            power = power * power;
            exponent >>= 1;
        }
        Ok(value)
    }
}

impl Add for F {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        Self(((u128::from(self.0) + u128::from(rhs.0)) % u128::from(P)) as u64)
    }
}

impl Sub for F {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        if self.0 >= rhs.0 {
            Self(self.0 - rhs.0)
        } else {
            Self(P - (rhs.0 - self.0))
        }
    }
}

impl Mul for F {
    type Output = Self;

    fn mul(self, rhs: Self) -> Self {
        Self(((u128::from(self.0) * u128::from(rhs.0)) % u128::from(P)) as u64)
    }
}

// Coordinates are little-endian in the basis (1, ω), where ω² = 7.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct E(F, F);

impl E {
    const ZERO: Self = Self(F::ZERO, F::ZERO);
    const ONE: Self = Self(F::ONE, F::ZERO);

    fn read([a, b]: [u64; 2]) -> Result<Self, &'static str> {
        if a >= P || b >= P {
            return Err("noncanonical field coordinate");
        }
        Ok(Self(F(a), F(b)))
    }

    fn words(self) -> [u64; 2] {
        [self.0.0, self.1.0]
    }

    fn conjugate(self) -> Self {
        Self(self.0, F::ZERO - self.1)
    }

    fn norm(self) -> F {
        self.0 * self.0 - F(7) * self.1 * self.1
    }

    fn inverse(self) -> Result<Self, &'static str> {
        let scale = self.norm().inverse()?;
        Ok(self.conjugate() * Self(scale, F::ZERO))
    }
}

impl Add for E {
    type Output = Self;

    fn add(self, rhs: Self) -> Self {
        Self(self.0 + rhs.0, self.1 + rhs.1)
    }
}

impl Sub for E {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        Self(self.0 - rhs.0, self.1 - rhs.1)
    }
}

impl Mul for E {
    type Output = Self;

    fn mul(self, rhs: Self) -> Self {
        Self(
            self.0 * rhs.0 + F(7) * self.1 * rhs.1,
            self.0 * rhs.1 + self.1 * rhs.0,
        )
    }
}

fn points([z0, z1]: [[u64; 2]; 2]) -> Result<[E; 2], &'static str> {
    let z0 = E::read(z0)?;
    let z1 = E::read(z1)?;
    if z0.1 == F::ZERO || z1.1 == F::ZERO {
        return Err("base-field evaluation point");
    }
    if z1 == z0 || z1 == z0.conjugate() {
        return Err("repeated conjugacy class");
    }
    Ok([z0, z1])
}

/// Derive required B(z) at both points from F G = A + T^(n+3) y + T^(n+4) B.
/// Input arrays use [constant, ω coefficient]. Point index zero selects the low bit.
/// TODO: authenticate F, A and B with their degree bounds at both points.
pub(super) fn reduce(
    point: [[u64; 2]; 20],
    y: [u64; 2],
    z: [[u64; 2]; 2],
    f: [[u64; 2]; 2],
    a: [[u64; 2]; 2],
) -> Result<[[u64; 2]; 2], &'static str> {
    let z = points(z)?;
    let y = E::read(y)?;
    let mut result = [[0; 2]; 2];
    for j in 0..2 {
        let f = E::read(f[j])?;
        let a = E::read(a[j])?;
        let mut power = z[j];
        let mut g = E::ONE;
        for coordinates in point {
            // G reverses the weights, so a zero bit contributes the power.
            let r = E::read(coordinates)?;
            g = g * (r + (E::ONE - r) * power);
            power = power * power;
        }
        if g == E::ZERO {
            return Err("zero evaluation of the reversed weights");
        }
        // power = z^n after twenty squarings, with n = 2^20.
        let middle = power * z[j] * z[j] * z[j];
        result[j] = ((f * g - a - middle * y) * (middle * z[j]).inverse()?).words();
    }
    Ok(result)
}

// For z = a + bω with b nonzero, L(z) = u + vω fixes the slope v/b.
fn line(z: E, value: E) -> Result<[F; 2], &'static str> {
    let slope = value.1 * z.1.inverse()?;
    Ok([value.0 - slope * z.0, slope])
}

/// Interpolate the unique polynomial of degree below four over the base field.
/// Returns its coefficients in ascending degree, including any leading zeroes.
pub(super) fn pads(z: [[u64; 2]; 2], values: [[u64; 2]; 2]) -> Result<[u64; 4], &'static str> {
    let [z0, z1] = points(z)?;
    let [c, d] = line(z0, E::read(values[0])?)?;
    // M(T) = (T − z0)(T − conjugate(z0)). Its two roots exclude z1.
    let m0 = z0.norm();
    let m1 = F::ZERO - z0.0 - z0.0;
    let m_at_z1 = E(m0, F::ZERO) + z1 * (E(m1, F::ZERO) + z1);
    let residual = E::read(values[1])? - E(c, F::ZERO) - z1 * E(d, F::ZERO);
    let [u, v] = line(z1, residual * m_at_z1.inverse()?)?;
    // L(T) + M(T)(u + vT) agrees at z0, z1 and both conjugates.
    Ok([(c + m0 * u).0, (d + m0 * v + m1 * u).0, (u + m1 * v).0, v.0])
}

#[cfg(test)]
mod tests {
    use super::{pads, reduce};

    // The reference uses plain residue pairs, without the reader's field
    // operators, inversions, CRT or product formula for the weight polynomial.
    type W = [u64; 2];
    const PRIME: u128 = 18_446_744_069_414_584_321;
    const MOD: u64 = PRIME as u64;
    const N: usize = 1 << 20;
    const Z: [W; 2] = [[3, MOD - 5], [MOD - 9, 7]];
    const ZERO: W = [0, 0];
    const ONE: W = [1, 0];

    fn add(x: W, y: W) -> W {
        std::array::from_fn(|i| ((x[i] as u128 + y[i] as u128) % PRIME) as u64)
    }

    fn mul(x: W, y: W) -> W {
        let [a, b] = x.map(u128::from);
        let [c, d] = y.map(u128::from);
        [
            ((a * c % PRIME + 7 * (b * d % PRIME)) % PRIME) as u64,
            ((a * d % PRIME + b * c % PRIME) % PRIME) as u64,
        ]
    }

    fn power(z: W, k: usize) -> W {
        match k {
            0 => ONE,
            k if k % 2 == 1 => mul(z, power(z, k - 1)),
            _ => power(mul(z, z), k / 2),
        }
    }

    fn eval(z: W, coefficients: [u64; 4]) -> W {
        coefficients
            .into_iter()
            .rev()
            .fold(ZERO, |v, c| add(mul(v, z), [c, 0]))
    }

    #[test]
    fn interpolation_of_base_cubics_in_both_orders() {
        for z in [Z, [[0, 1], [0, 2]], [[1, 1], [1, MOD - 2]]] {
            for coefficients in [
                [0; 4],
                [1, 0, 0, 0],
                [0, 1, 0, 0],
                [0, 0, 1, 0],
                [0, 0, 0, 1],
                [MOD - 1, MOD - 2, MOD - 3, MOD - 4],
            ] {
                let values = z.map(|t| eval(t, coefficients));
                assert_eq!(pads(z, values), Ok(coefficients));
                assert_eq!(pads([z[1], z[0]], [values[1], values[0]]), Ok(coefficients));
            }
            let values = [[MOD - 1, 171], [19, MOD - 2]];
            let interpolated = pads(z, values).unwrap();
            assert_eq!(z.map(|t| eval(t, interpolated)), values);
        }
    }

    #[test]
    fn direct_split_of_both_pad_blocks_and_three_table_words() {
        let i = 0x53f2a;
        let point = std::array::from_fn(|j| [((i >> j) & 1) as u64, 0]);
        // χ_i = 1 and all other χ vanish. X has entries 3, 4 and 5
        // at 0, i and n−1. Multiplication by G just shifts degrees.
        let p = [MOD - 1, 0, 31, 57];
        let q = [90, 101, MOD - 1, MOD - 2];
        let f = Z.map(|z| {
            let x = add(
                [3, 0],
                add(mul([4, 0], power(z, i)), mul([5, 0], power(z, N - 1))),
            );
            add(
                eval(z, p),
                add(mul(power(z, 4), x), mul(power(z, N + 4), eval(z, q))),
            )
        });
        let a = Z.map(|z| {
            mul(
                power(z, N - 1 - i),
                add(eval(z, p), mul([3, 0], power(z, 4))),
            )
        });
        let b = Z.map(|z| mul(power(z, N - 2 - i), add([5, 0], mul(z, eval(z, q)))));
        assert_eq!(reduce(point, [4, 0], Z, f, a), Ok(b));
        assert_ne!(reduce(point, [4, 1], Z, f, a).unwrap(), b);
        let mut wrong_f = f;
        wrong_f[1] = add(wrong_f[1], ONE);
        assert_ne!(reduce(point, [4, 0], Z, wrong_f, a).unwrap(), b);
        let mut wrong_a = a;
        wrong_a[0] = add(wrong_a[0], ONE);
        assert_ne!(reduce(point, [4, 0], Z, f, wrong_a).unwrap(), b);
    }

    fn visit_weights(point: &[W], w: W, visit: &mut impl FnMut(W)) {
        if let Some((&r, rest)) = point.split_last() {
            visit_weights(rest, mul(w, add(ONE, mul([MOD - 1, 0], r))), visit);
            visit_weights(rest, mul(w, r), visit);
        } else {
            visit(w);
        }
    }

    #[test]
    fn dense_weight_convolution_with_one_monomial() {
        // F = T^(4+i). Enumerate all 2^20 basis weights in ascending
        // address order and evaluate each half of FG by Horner's rule.
        let i = 0x7061d;
        let point = std::array::from_fn(|j| [MOD - (1 + j as u64), 97 + 11 * j as u64]);
        let mut a = [ZERO; 2];
        let mut b = [ZERO; 2];
        let mut y = ZERO;
        let mut k = 0;
        visit_weights(&point, ONE, &mut |weight| {
            if k == i {
                y = weight;
            } else {
                let target = if k < i { &mut b } else { &mut a };
                for j in 0..2 {
                    target[j] = add(mul(target[j], Z[j]), weight);
                }
            }
            k += 1;
        });
        assert_eq!(k, N);
        let f = Z.map(|z| power(z, i + 4));
        for j in 0..2 {
            a[j] = mul(a[j], f[j]);
        }
        assert_eq!(reduce(point, y, Z, f, a), Ok(b));
    }

    #[test]
    fn both_readers_reject_base_and_repeated_orbits() {
        for z in [
            [ZERO, Z[1]],
            [Z[0], ONE],
            [Z[0], Z[0]],
            [Z[0], [3, 5]],
            [[MOD, 1], Z[1]],
            [Z[0], [1, u64::MAX]],
        ] {
            assert!(pads(z, Z).is_err());
            assert!(reduce([ZERO; 20], ZERO, z, Z, Z).is_err());
        }
    }

    #[test]
    fn every_input_must_be_canonical() {
        for j in 0..2 {
            let mut bad = ZERO;
            bad[j] = MOD;
            assert!(reduce([ZERO; 20], bad, Z, Z, Z).is_err());
            for i in 0..20 {
                let mut point = [ZERO; 20];
                point[i] = bad;
                assert!(reduce(point, ZERO, Z, Z, Z).is_err());
            }
            for i in 0..2 {
                let mut bad_pair = Z;
                bad_pair[i] = bad;
                assert!(pads(Z, bad_pair).is_err());
                assert!(reduce([ZERO; 20], ZERO, Z, bad_pair, Z).is_err());
                assert!(reduce([ZERO; 20], ZERO, Z, Z, bad_pair).is_err());
            }
        }
    }

    #[test]
    fn either_weight_evaluation_may_vanish() {
        let mut point = [ZERO; 20];
        // r_0 = (7 + ω)/6 solves r_0 + (1 − r_0)ω = 0.
        let sixth = MOD - (MOD - 1) / 6;
        point[0] = [sixth + 1, sixth];
        for z in [[[0, 1], Z[0]], [Z[0], [0, 1]]] {
            assert_eq!(
                reduce(point, ZERO, z, Z, Z),
                Err("zero evaluation of the reversed weights")
            );
        }
    }
}
