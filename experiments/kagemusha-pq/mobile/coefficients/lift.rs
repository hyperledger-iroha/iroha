//! Exact lift of 81 real-coefficient Goldilocks polynomial claims to q64.
//!
//! This uses the integer convolution in `PQ-joint-ky6dgAi6/lift/bridge.rs`.
//! Here each source coefficient is a base-field scalar. Only generation of the
//! two extension power tables uses u² = 7. The coefficient order is the one in
//! `input/mobile/tensor/README.md`, omitting separately known fixed columns.
//!
//! This is a host-side honest witness builder. The outputs are private witness
//! data. A proof using them still needs binding of the original coefficients,
//! canonical digits and signed ranges, as well as a hiding argument.

const N: usize = 1 << 15;
const COLUMNS: [usize; 3] = [53, 10, 16];
const P: u64 = 0xffff_ffff_0000_0001;
const Q: u64 = 0xffff_ffff_ffff_ffc5;
const B: i64 = 1 << 16;
const CARRY_LIMIT: i64 = 1 << 33;
const CLAIMS: usize = 81;
const WIDTH: usize = 12;

// At most 4*N digit products contribute at any position of the input
// convolution. At most four contribute in the quotient times p. These
// inequalities separately bound the positive and negative numerators
// including the incoming carry. Dividing by B preserves the strict bound.
// With independently range-checked digits and carries every residual
// has magnitude below 2*B*CARRY_LIMIT = 2^50 < q.
const _: () = {
    assert!(4 * N as i64 * (B - 1) * (B - 1) + CARRY_LIMIT < B * CARRY_LIMIT);
    assert!(4 * (B - 1) * (B - 1) + B + CARRY_LIMIT < B * CARRY_LIMIT);
    assert!(2 * B as u128 * (CARRY_LIMIT as u128) < Q as u128);
    assert!(COLUMNS[0] + COLUMNS[1] + COLUMNS[2] + 2 == CLAIMS);
};

fn extension_product([a, b]: [u64; 2], [c, d]: [u64; 2]) -> [u64; 2] {
    // Reduce each 64-by-64 product before adding or multiplying by seven.
    let m = u128::from(P);
    let mul = |x: u64, y: u64| (u128::from(x) * u128::from(y)) % m;
    [
        ((mul(a, c) + 7 * mul(b, d)) % m) as u64,
        ((mul(a, d) + mul(b, c)) % m) as u64,
    ]
}

/// Ascending powers of the supplied pair of points (z and gz), from degree
/// zero through 32767. Each point is expressed as [constant, u coefficient].
pub fn powers(z: [[u64; 2]; 2]) -> [Vec<[u64; 2]>; 2] {
    z.map(|point| {
        let mut table = Vec::with_capacity(N);
        let mut current = [1, 0];
        for _ in 0..N {
            table.push(current);
            current = extension_product(current, point);
        }
        table
    })
}

fn digits(x: u64) -> [i64; 4] {
    std::array::from_fn(|j| ((x >> (16 * j)) & 0xffff) as i64)
}

// For a component, the unreduced integer dot product S can have 143 bits.
// Normalize in radix B and divide from the most significant end. The top
// slot may exceed B but is below 2^33 and is processed first. Thereafter
// the dividend is below p*B, and the quotient h < N*p fits five digits.
fn component(mut a: [i64; 8], y: u64) -> Result<[u64; WIDTH], &'static str> {
    let mut normal = a;
    for k in 0..7 {
        normal[k + 1] += normal[k] / B;
        normal[k] %= B;
    }
    let mut h = 0u128;
    let mut remainder = 0u128;
    for d in normal.into_iter().rev() {
        let dividend = remainder * (B as u128) + d as u128;
        h = h * (B as u128) + dividend / u128::from(P);
        remainder = dividend % u128::from(P);
    }
    if remainder != u128::from(y) {
        return Err("Goldilocks evaluation mismatch");
    }
    if h >= (N as u128) * u128::from(P) {
        return Err("quotient exceeds lift bound");
    }
    let mut out = [0u64; WIDTH];
    for (k, slot) in out[..5].iter_mut().enumerate() {
        *slot = ((h >> (16 * k)) & 0xffff) as u64;
        for (l, p_l) in digits(P).into_iter().enumerate() {
            a[k + l] -= *slot as i64 * p_l;
        }
    }
    for (k, d) in digits(y).into_iter().enumerate() {
        a[k] -= d;
    }
    // A[k] - (h*p)[k] - y[k] + t[k] = B*t[k+1], t[0] = t[8] = 0.
    let mut carry = 0i64;
    for (k, term) in a.into_iter().enumerate() {
        let numerator = term + carry;
        if numerator % B != 0 {
            return Err("nonintegral lift carry");
        }
        carry = numerator / B;
        if carry.abs() >= CARRY_LIMIT {
            return Err("lift carry exceeds bound");
        }
        if k < 7 {
            out[5 + k] = if carry < 0 {
                Q - carry.unsigned_abs()
            } else {
                carry as u64
            };
        }
    }
    if carry != 0 {
        return Err("nonzero final lift carry");
    }
    Ok(out)
}

fn append_claim(
    out: &mut Vec<u64>,
    column: &[u64],
    weights: &[[u64; 2]],
    target: [u64; 2],
) -> Result<(), &'static str> {
    let mut sums = [[0i64; 8]; 2];
    for (&x, &weight) in column.iter().zip(weights) {
        let input = digits(x);
        for (sum, w) in sums.iter_mut().zip(weight) {
            let d = digits(w);
            for (i, &xi) in input.iter().enumerate() {
                for (j, &wj) in d.iter().enumerate() {
                    sum[i + j] += xi * wj;
                }
            }
        }
    }
    for (s, y) in sums.into_iter().zip(target) {
        out.extend(component(s, y)?);
    }
    Ok(())
}

/// Check 53 wire, 10 product and 16 quotient evaluations at z, followed
/// by product columns 0 and 1 at gz. Each source vector is column-major
/// with 32768 ascending coefficients per column. Inputs must be canonical.
///
/// Returns exactly 1944 canonical q64 words. At offset 12*(2*claim+limb),
/// the first five words are the little-endian radix-65536 digits of the
/// integer quotient, with digit 4 below 32768. Next come carries t[1..=7]
/// as residues modulo q64, each having signed magnitude below 2^33.
///
/// # Errors
/// Rejects incorrect lengths, noncanonical inputs, false evaluations and
/// any violation of the exact division or carry bounds.
pub fn prepare(
    xs: &[Vec<u64>; 3],
    z: [[u64; 2]; 2],
    ys: &[[u64; 2]; 81],
) -> Result<Vec<u64>, &'static str> {
    if xs
        .iter()
        .zip(COLUMNS)
        .any(|(group, columns)| group.len() != N * columns)
    {
        return Err("invalid source column count");
    }
    if z.iter().chain(ys).flatten().any(|&x| x >= P) || xs.iter().flatten().any(|&x| x >= P) {
        return Err("noncanonical Goldilocks input");
    }
    let [local, shifted] = powers(z);
    let unshifted_columns = xs.iter().flat_map(|group| group.chunks_exact(N));
    let shifted_columns = xs[1][..2 * N].chunks_exact(N);
    let mut out = Vec::with_capacity(CLAIMS * 2 * WIDTH);
    for (column, &target) in unshifted_columns.zip(&ys[..CLAIMS - 2]) {
        append_claim(&mut out, column, &local, target)?;
    }
    for (column, &target) in shifted_columns.zip(&ys[CLAIMS - 2..]) {
        append_claim(&mut out, column, &shifted, target)?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_and_power_order() {
        assert_eq!(extension_product([P - 1, P - 1], [P - 1, P - 1]), [8, 2]);
        let [zero, u] = powers([[0, 0], [0, 1]]);
        assert_eq!((zero.len(), u.len()), (N, N));
        assert_eq!(zero[0], [1, 0]);
        assert!(zero[1..].iter().all(|&pair| pair == [0, 0]));
        assert_eq!(u[..5], [[1, 0], [0, 1], [7, 0], [0, 7], [49, 0]]);
        assert_eq!(
            digits(0x0123_4567_89ab_cdef),
            [0xcdef, 0x89ab, 0x4567, 0x0123]
        );
    }

    #[test]
    fn signs_and_large_exact_quotient() {
        // B² * B² = p + (B²-1), with the first four carries negative.
        let mut a = [0; 8];
        a[4] = 1;
        let row = component(a, (1 << 32) - 1).unwrap();
        assert_eq!(row, [1, 0, 0, 0, 0, Q - 1, Q - 1, Q - 1, Q - 1, 0, 0, 0]);
        let mut a = [0; 8];
        a[0] = (B - 1) * (B - 1);
        let row = component(a, a[0] as u64).unwrap();
        assert_eq!(row[5], (B - 2) as u64);

        // The full dot product N*(p-1)^2 does not fit u128. Its quotient
        // is N*(p-2), and the remainder is N.
        let mut out = vec![];
        append_claim(
            &mut out,
            &vec![P - 1; N],
            &vec![[P - 1, 0]; N],
            [N as u64, 0],
        )
        .unwrap();
        assert_eq!(out.len(), 24);
        assert_eq!(out[4], N as u64 - 1);
        assert_eq!(quotient(&out[..5]), N as u128 * u128::from(P - 2));
        assert_eq!(out[12..], [0; 12]);
    }

    fn quotient(words: &[u64]) -> u128 {
        words
            .iter()
            .rev()
            .fold(0, |x, &d| (x << 16) + u128::from(d))
    }

    // Independent reverse Horner evaluation. Reduce the public 7*d before
    // each product so the complete multiply never exceeds 128 bits.
    fn horner(x: &[u64], [c, d]: [u64; 2]) -> [u64; 2] {
        let p = u128::from(P);
        let c = u128::from(c);
        let d = u128::from(d);
        let d7 = 7 * d % p;
        let [a, b] = x.iter().rev().fold([0u128; 2], |[a, b], &s| {
            [
                (a * c % p + b * d7 % p + u128::from(s)) % p,
                (a * d % p + b * c % p) % p,
            ]
        });
        [a as u64, b as u64]
    }

    // Divide each integer product separately, then add the remainders.
    // Reconstruct the signed integer equations in a wider accumulator.
    fn check_row(x: &[u64], w: &[[u64; 2]], limb: usize, y: u64, row: &[u64]) {
        let p = u128::from(P);
        let mut h = 0u128;
        let mut rem = 0u128;
        let mut eq = [0i128; 8];
        for (&s, pair) in x.iter().zip(w) {
            let v = pair[limb];
            let prod = u128::from(s) * u128::from(v);
            h += prod / p;
            rem += prod % p;
            for a in 0..4 {
                for b in 0..4 {
                    eq[a + b] +=
                        i128::from((s >> (a * 16)) & 65535) * i128::from((v >> (b * 16)) & 65535);
                }
            }
        }
        assert_eq!(rem % p, u128::from(y));
        assert_eq!(quotient(&row[..5]), h + rem / p);
        assert!(row[..5].iter().all(|&v| v < 65536));
        assert!(row[4] < 32768);
        for k in 0..4 {
            eq[k] -= i128::from((y >> (16 * k)) & 65535);
            for j in 0..5 {
                eq[j + k] -= i128::from(row[j]) * i128::from((P >> (16 * k)) & 65535);
            }
        }
        for (k, &t) in row[5..].iter().enumerate() {
            assert!(t < Q);
            let signed = i128::from(t) - if t > Q / 2 { i128::from(Q) } else { 0 };
            assert!(signed.abs() < 1 << 33);
            eq[k] -= 65536 * signed;
            eq[k + 1] += signed;
        }
        assert_eq!(eq, [0; 8]);
    }

    #[test]
    fn all_claims_match_independent_horner_and_digit_identities() {
        // Deterministic public test values use all four digits and distinguish every column.
        let xs = std::array::from_fn(|group| {
            (0..N * COLUMNS[group])
                .map(|i| {
                    let n = ((group as u64 + 1) << 40) + i as u64;
                    n.wrapping_mul(0xa0761d6478bd642f).rotate_left(23) % P
                })
                .collect::<Vec<_>>()
        });
        let z = [
            [P - 13, 0x1000_0000_1234_5678],
            [0x2345_6789_abcd_ef01, P - 19],
        ];
        let source = |claim: usize| {
            let (g, c) = match claim {
                0..=52 => (0, claim),
                53..=62 => (1, claim - 53),
                63..=78 => (2, claim - 63),
                _ => (1, claim - 79),
            };
            &xs[g][c * N..(c + 1) * N]
        };
        let mut ys = std::array::from_fn(|i| horner(source(i), z[usize::from(i >= 79)]));
        let helper = prepare(&xs, z, &ys).unwrap();
        assert_eq!(helper.len(), 1944);
        let ws = powers(z);
        for (i, target) in ys.iter().enumerate() {
            for (limb, &y) in target.iter().enumerate() {
                let offset = 12 * (2 * i + limb);
                check_row(
                    source(i),
                    &ws[usize::from(i >= 79)],
                    limb,
                    y,
                    &helper[offset..offset + 12],
                );
            }
        }
        ys[80][1] = (ys[80][1] + 1) % P;
        assert!(prepare(&xs, z, &ys).is_err());
    }

    #[test]
    fn rejects_invalid_shapes_and_noncanonical_words() {
        let mut xs = COLUMNS.map(|cols| vec![0; cols * N]);
        let mut z = [[1, 0], [2, 0]];
        let mut ys = [[0; 2]; CLAIMS];
        z[1][1] = P;
        assert!(prepare(&xs, z, &ys).is_err());
        z[1][1] = 0;
        ys[80][0] = P;
        assert!(prepare(&xs, z, &ys).is_err());
        ys[80][0] = 0;
        xs[2][16 * N - 1] = P;
        assert!(prepare(&xs, z, &ys).is_err());
        xs[2].pop();
        assert!(prepare(&xs, z, &ys).is_err());
        xs[2].extend([0, 0]);
        assert!(prepare(&xs, z, &ys).is_err());
    }
}
