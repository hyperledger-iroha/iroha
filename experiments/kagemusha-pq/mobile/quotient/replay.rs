//! Standalone arithmetic replay of the two six-polynomial linear reads.
//! Generated inputs only. No digest, transcript, wallet or acceptance logic.

mod reader;

#[cfg(test)]
mod replay {
    use super::reader;
    use std::array::from_fn;

    type W = [u64; 2];
    type Roots = [W; 2];
    type Coins = [[W; 3]; 2];
    const P: u64 = 18_446_744_069_414_584_321;
    const ZERO: W = [0, 0];
    const ONE: W = [1, 0];
    const N: usize = 1 << 20;
    const WIDTH: usize = 2 * N;
    const CAPS: [usize; 3] = [N + 8, N + 3, N + 3];
    const Z: Roots = [[P - 7, P - 11], [5, 47]];
    const DRAW: Coins = [
        [[P - 1, 13], [3, 5], [7, P - 1]],
        [[91, 0], [P - 2, P - 3], [P - 41, 43]],
    ];

    // Fold 64-bit high halves via 2^64 = 2^32−1 and 2^96 = −1 mod p.
    // The intermediate is at least 0 and less than 3p. No division or
    // base-field inversions from the target reader enter this arithmetic.
    fn residue(x: u128) -> u64 {
        let low = x as u64;
        let high = (x >> 64) as u64;
        let tail = (high & u64::from(u32::MAX)) * u64::from(u32::MAX);
        let mut r = u128::from(low) + u128::from(tail) + u128::from(P - (high >> 32));
        for _ in 0..2 {
            if r >= u128::from(P) {
                r -= u128::from(P);
            }
        }
        r as u64
    }

    fn add(x: W, y: W) -> W {
        from_fn(|j| residue(u128::from(x[j]) + u128::from(y[j])))
    }
    fn sub(x: W, y: W) -> W {
        from_fn(|j| residue(u128::from(x[j]) + u128::from(P - y[j])))
    }
    fn mul(x: W, y: W) -> W {
        // Karatsuba product in the (1, ω) basis.
        let prod = |a: u64, b: u64| residue(u128::from(a) * u128::from(b));
        let ac = prod(x[0], y[0]);
        let bd = prod(x[1], y[1]);
        let sum = |[a, b]: W| residue(u128::from(a) + u128::from(b));
        [
            residue(u128::from(ac) + 7 * u128::from(bd)),
            residue(u128::from(prod(sum(x), sum(y))) + u128::from(P - ac) + u128::from(P - bd)),
        ]
    }
    fn pow(t: W, k: usize) -> W {
        match k {
            0 => ONE,
            k if k % 2 == 1 => mul(t, pow(t, k - 1)),
            _ => pow(mul(t, t), k / 2),
        }
    }

    // Ascending powers, including all leading zeroes of shifted vectors.
    fn read(coeffs: &[W], t: W, shift: usize) -> W {
        let mut value = ZERO;
        let mut x = ONE;
        for _ in 0..shift {
            x = mul(x, t);
        }
        for &c in coeffs {
            value = add(value, mul(x, c));
            x = mul(x, t);
        }
        value
    }

    // Synthetic division by one linear factor, applied twice. Each
    // remainder is derived from the coefficients, never from a claim.
    fn linear(v: &[W], t: W) -> (Vec<W>, W) {
        let mut out = vec![ZERO; v.len() - 1];
        let mut r = *v.last().unwrap();
        for j in (0..out.len()).rev() {
            out[j] = r;
            r = add(v[j], mul(r, t));
        }
        (out, r)
    }
    fn divided(v: &[W], [u, v1]: Roots) -> (Vec<W>, [W; 2]) {
        let (first, at_u) = linear(v, u);
        let (q, slope) = linear(&first, v1);
        (q, [sub(at_u, mul(slope, u)), slope])
    }

    // Compare every coefficient in T^s(U−L) and Z·(T^s Q), with
    // Z = (T−u)(T−v). This replay computes the convolution from low
    // to high and checks the length of the implicit zero prefix too.
    fn check_coefficients(v: &[W], q: &[W], line: [W; 2], [u, w]: Roots, cap: usize) {
        let shift = WIDTH - (cap - 2);
        assert!(v.len() <= cap);
        assert_eq!(q.len() + 2, v.len());
        assert!(shift + q.len() <= WIDTH);
        if v.len() == cap {
            assert_eq!(shift + q.len(), WIDTH);
            assert_ne!(q[q.len() - 1], ZERO);
        }
        let mut actual = vec![ZERO; v.len()];
        let z = [mul(u, w), sub(ZERO, add(u, w)), ONE];
        for (j, &term) in q.iter().enumerate() {
            for (k, factor) in z.into_iter().enumerate() {
                actual[j + k] = add(actual[j + k], mul(term, factor));
            }
        }
        for (i, &target) in v.iter().enumerate() {
            let want = sub(target, line.get(i).copied().unwrap_or(ZERO));
            assert_eq!(actual[i], want, "degree {}", i + shift);
        }
    }

    fn exercise(input: [&[W]; 3], roots: Roots, coins: Coins) {
        let claims = input.map(|v| roots.map(|z| read(v, z, 0)));
        let rows = reader::joint(roots, claims, coins).unwrap();
        let mut reversed = roots;
        reversed.reverse();
        let swapped = claims.map(|[a, b]| [b, a]);
        assert_eq!(reader::joint(reversed, swapped, coins), Ok(rows));
        assert_eq!(
            reader::joint(roots, claims, [coins[1], coins[0]]),
            Ok([rows[1], rows[0]])
        );
        let mut target = [ZERO; 2];
        let mut actual = [ZERO; 2];
        for k in 0..3 {
            let (q, line) = divided(input[k], roots);
            check_coefficients(input[k], &q, line, roots, CAPS[k]);
            assert_eq!(claims[k], roots.map(|z| read(&line, z, 0)));
            let shift = WIDTH - (CAPS[k] - 2);
            for j in 0..2 {
                let row = rows[j];
                let [alpha, beta, t] = coins[j];
                assert_eq!(row[..3], coins[j]);
                let mix = [ONE, alpha, beta][k];
                let [u, v] = roots;
                let neg_z = sub(mul(add(u, v), t), add(mul(t, t), mul(u, v)));
                let source = mul(mix, pow(t, shift));
                assert_eq!(row[3 + k], source);
                assert_eq!(row[6 + k], mul(neg_z, mix));
                let wanted = mul(source, read(&line, t, 0));
                let got = add(
                    mul(row[3 + k], read(input[k], t, 0)),
                    mul(row[6 + k], read(&q, t, shift)),
                );
                assert_eq!(wanted, got);
                target[j] = add(target[j], wanted);
                actual[j] = add(actual[j], got);
            }
        }
        assert_eq!(target, rows.map(|row| row[9]));
        assert_eq!(actual, target);
        for k in 0..3 {
            for i in 0..2 {
                let mut changed = claims;
                changed[k][i] = add(changed[k][i], ONE);
                let updated = reader::joint(roots, changed, coins).unwrap();
                for j in 0..2 {
                    assert_ne!(updated[j][9], actual[j]);
                }
            }
        }
    }

    #[test]
    fn field_reduction_checks_boundaries() {
        let values = [0, 1, 2, u64::from(u32::MAX), 1 << 32, P - 1, P, u64::MAX];
        for &hi in &values {
            for &lo in &values {
                let number = (u128::from(hi) << 64) | u128::from(lo);
                assert_eq!(u128::from(residue(number)), number % u128::from(P));
            }
        }
        assert_eq!(mul([0, 1], [0, 1]), [7, 0]);
        assert_eq!(mul([P - 1, P - 1], [P - 2, P - 2]), [16, 4]);
    }

    #[test]
    fn varied_lengths_and_valid_draws() {
        for (seed, roots, coins) in [
            (3, Z, DRAW),
            (
                8,
                [[0, 1], [0, 2]],
                [[[1, 0], [1, 0], ONE], [[0, 3], [P - 1, 0], [P - 1, 0]]],
            ),
            (
                31,
                [[11, 9], [11, 5]],
                [
                    [[0, 31], [1, 1], [11, P - 9]],
                    [[1, 0], [1, 0], [11, P - 5]],
                ],
            ),
            (
                64,
                [[9, 1], [2, P - 1]],
                [[[71, 1], [7, 3], [3, 5]], [[0, 3], [41, 9], [3, P - 5]]],
            ),
        ] {
            let polynomials: [Vec<W>; 3] = from_fn(|k| {
                (0..seed + k)
                    .map(|i| {
                        let r = (i * i + k + 1) as u64;
                        [P - r, if k == 0 { 0 } else { r + 1 }]
                    })
                    .collect()
            });
            exercise(polynomials.each_ref().map(Vec::as_slice), roots, coins);
        }
        exercise(
            [&[ZERO; 3], &[ONE, ZERO, ZERO], &[ONE, [3, 9], ZERO]],
            Z,
            DRAW,
        );
    }

    #[test]
    fn root_coin_and_canonical_guards() {
        let claims = [[ZERO; 2]; 3];
        for j in 0..2 {
            let [x, y] = Z[1 - j];
            for v in [ZERO, ONE, [P - 1, 0], [x, y], [x, P - y]] {
                let mut roots = Z;
                roots[j] = v;
                assert!(reader::joint(roots, claims, DRAW).is_err());
            }
            for t in [Z[0], Z[1], DRAW[1 - j][2]] {
                let mut coins = DRAW;
                coins[j][2] = t;
                assert!(reader::joint(Z, claims, coins).is_err());
            }
            for limb in 0..2 {
                for bad in [P, u64::MAX] {
                    let mut roots = Z;
                    roots[j][limb] = bad;
                    assert!(reader::joint(roots, claims, DRAW).is_err());
                    for k in 0..3 {
                        let mut coins = DRAW;
                        coins[j][k][limb] = bad;
                        assert!(reader::joint(Z, claims, coins).is_err());
                        coins[j][k] = ZERO;
                        assert!(reader::joint(Z, claims, coins).is_err());
                        let mut corrupted = claims;
                        corrupted[k][j][limb] = bad;
                        assert!(reader::joint(Z, corrupted, DRAW).is_err());
                    }
                }
            }
        }
    }

    #[test]
    fn full_length_gap_and_both_joint_queries() {
        // Sparse X with both four-word pads. Use twenty nonbase coordinates
        // to build the entire tensor of weights. Accumulate actual polynomial
        // coefficients by direct convolution over the twelve nonzero inputs.
        let point: [W; 20] = from_fn(|j| [13 + j as u64, P - 31 - 5 * j as u64]);
        let mut weights = Vec::with_capacity(N);
        weights.push(ONE);
        for r in point {
            for i in 0..weights.len() {
                let term = weights[i];
                weights[i] = mul(term, sub(ONE, r));
                weights.push(mul(term, r));
            }
        }
        assert_eq!(weights.len(), N);
        assert_eq!(weights.iter().copied().fold(ZERO, add), ONE);
        let mut f = vec![ZERO; CAPS[0]];
        let mut product = vec![ZERO; 2 * N + 7];
        for (j, i) in [
            0,
            1,
            2,
            3,
            4,
            127,
            N / 2 + 7,
            N + 3,
            N + 4,
            N + 5,
            N + 6,
            N + 7,
        ]
        .into_iter()
        .enumerate()
        {
            f[i] = [P - 191 - 23 * j as u64, 0];
            for (dest, &w) in product[i..i + N].iter_mut().zip(weights.iter().rev()) {
                *dest = add(*dest, mul(f[i], w));
            }
        }
        let (a, rest) = product.split_at(N + 3);
        let (y, b) = rest.split_first().unwrap();
        assert_eq!(a.len(), CAPS[1]);
        assert_eq!(b.len(), CAPS[2]);
        let dot = f[4..N + 4]
            .iter()
            .zip(&weights)
            .fold(ZERO, |y, (&x, &w)| add(y, mul(x, w)));
        assert_eq!(dot, *y);
        let values = |input: &[W]| Z.map(|z| read(input, z, 0));
        assert_eq!(
            reader::reduce(point, dot, Z, values(&f), values(a)),
            Ok(values(b))
        );
        exercise([&f, a, b], Z, DRAW);
        eprintln!(
            "coefficient_lengths={CAPS:?} shifted_width={WIDTH} original_terms={} shifted_quotient_terms={} joint_rows=2",
            CAPS.iter().sum::<usize>(),
            CAPS.iter().sum::<usize>() - 6
        );
    }
}
