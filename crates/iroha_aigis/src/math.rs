//! Aigis-Sig2 ring arithmetic in Z_q[X]/(X^256 + 1).

pub(crate) const Q: i32 = 3_870_721;
pub(crate) const N: usize = 256;
pub(crate) const K: usize = 5;
pub(crate) const L: usize = 4;
pub(crate) const D: u32 = 14;
pub(crate) const GAMMA1: i32 = 131_072;
pub(crate) const GAMMA2: i32 = 322_560;
pub(crate) const BETA1: i32 = 120;
pub(crate) const BETA2: i32 = 275;

pub(crate) type Poly = [i32; N];
pub(crate) type Matrix = [[Poly; L]; K];

const fn product(a: i32, b: i32) -> i32 {
    ((a as i64 * b as i64).rem_euclid(Q as i64)) as i32
}

// The reference stores these twiddles multiplied by 2^32 (Montgomery form).
// Here both the twiddles and sampled matrix are ordinary residues.
const TWIDDLES: Poly = {
    let mut table = [0; N];
    let mut power = 1;
    let mut i = 0;
    while i < N {
        table[(i as u8).reverse_bits() as usize] = power;
        power = product(power, 19_602);
        i += 1;
    }
    table
};

pub(crate) fn ntt(mut a: Poly) -> Poly {
    let mut width = N / 2;
    let mut k = 1;
    while width > 0 {
        for block in a.chunks_exact_mut(width * 2) {
            let (left, right) = block.split_at_mut(width);
            for (x, y) in left.iter_mut().zip(right) {
                let t = product(TWIDDLES[k], *y);
                *y = (*x - t).rem_euclid(Q);
                *x = (*x + t).rem_euclid(Q);
            }
            k += 1;
        }
        width /= 2;
    }
    a
}

fn inverse_ntt(mut a: Poly) -> Poly {
    let mut width = 1;
    let mut k = N;
    while width < N {
        for block in a.chunks_exact_mut(width * 2) {
            k -= 1;
            let (left, right) = block.split_at_mut(width);
            for (x, y) in left.iter_mut().zip(right) {
                let t = *x;
                *x = (t + *y).rem_euclid(Q);
                *y = product(-TWIDDLES[k], t - *y);
            }
        }
        width *= 2;
    }
    a.map(|x| product(x, 3_855_601)) // 256^-1 mod q
}

/// Evaluate a matrix row on a vector already in the NTT domain.
pub(crate) fn row_product(row: &[Poly; L], vector: &[Poly; L]) -> Poly {
    inverse_ntt(std::array::from_fn(|i| {
        (0..L)
            .map(|j| product(row[j][i], vector[j][i]))
            .sum::<i32>()
            % Q
    }))
}

/// Recover one verification row of A·z − c·(2^D t₁) from transformed operands.
pub(crate) fn verification_row(row: &[Poly; L], z: &[Poly; L], c: &Poly, t: &Poly) -> Poly {
    // Linearity lets the two products share the inverse transform. All inputs
    // are residues, so even (L + 1)·(Q − 1)² < 2^47 fits before reduction.
    inverse_ntt(std::array::from_fn(|i| {
        let az = (0..L)
            .map(|j| i64::from(row[j][i]) * i64::from(z[j][i]))
            .sum::<i64>();
        (az - i64::from(c[i]) * i64::from(t[i])).rem_euclid(i64::from(Q)) as i32
    }))
}

/// Multiply two transformed polynomials, returning ordinary coefficients.
pub(crate) fn multiply(left: &Poly, right: &Poly) -> Poly {
    inverse_ntt(std::array::from_fn(|i| product(left[i], right[i])))
}

pub(crate) fn centered(a: i32) -> i32 {
    (a + Q / 2).rem_euclid(Q) - Q / 2
}

/// Return high and centered low digits, including the wrap from 6 to 0.
pub(crate) fn decompose(a: i32) -> (i32, i32) {
    let a = a.rem_euclid(Q);
    let high = (a + GAMMA2 - 1) / (2 * GAMMA2);
    if high == 6 {
        (0, a - Q)
    } else {
        (high, a - high * 2 * GAMMA2)
    }
}

pub(crate) fn power2round(a: i32) -> (u8, i32) {
    let a = a.rem_euclid(Q);
    let high = (a + (1 << (D - 1)) - 1) >> D;
    (high as u8, a - (high << D))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transform_roundtrip_and_negacyclic_product() {
        let a = std::array::from_fn(|i| i32::try_from(i).unwrap() * 51_127 % Q);
        let mut x = [0; N];
        x[1] = 1;
        assert_eq!(inverse_ntt(ntt(a)), a);
        let expected = std::array::from_fn(|i| {
            if i == 0 {
                centered(-a[N - 1]).rem_euclid(Q)
            } else {
                a[i - 1]
            }
        });
        let x = ntt(x);
        let a = ntt(a);
        assert_eq!(multiply(&a, &x), expected);
        assert_eq!(row_product(&[a, [0; N], [0; N], [0; N]], &[x; L]), expected);
    }

    #[test]
    fn verification_row_matches_separate_inverse_transforms() {
        let max = [Q - 1; N];
        let zero = [0; N];
        let check = |row: [Poly; L], z: [Poly; L], c: Poly, t: Poly| {
            let az = row_product(&row, &z);
            let ct = multiply(&c, &t);
            let expected = std::array::from_fn(|i| (az[i] - ct[i]).rem_euclid(Q));
            assert_eq!(verification_row(&row, &z, &c, &t), expected);
        };
        check([max; L], [max; L], zero, zero);
        check([zero; L], [zero; L], max, max);
        let row = std::array::from_fn(|j| {
            std::array::from_fn(|i| (i32::try_from(i + j * N).unwrap() * 51_127) % Q)
        });
        let z = row.map(ntt);
        check(row, z, z[0], z[L - 1]);
    }

    #[test]
    fn rounding_boundaries() {
        assert_eq!(power2round(8192), (0, 8192));
        assert_eq!(power2round(8193), (1, -8191));
        assert_eq!(power2round(Q - 1).0, 236);
        assert_eq!(decompose(GAMMA2), (0, GAMMA2));
        assert_eq!(decompose(GAMMA2 + 1), (1, 1 - GAMMA2));
        assert_eq!(decompose(Q - 1), (0, -1));
    }
}
