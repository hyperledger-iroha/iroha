// This is an algebraic test in the private mask_test module of a staged wallet.
// It never constructs or verifies a proof or substitutes for a commitment.

// Interpolate over the base field using the two conjugate pairs.
fn lift_pair(z: E, y: [E; 2]) -> [F; 4] {
    let line = |t: E, v: E| {
        let a = v.0[1] / t.0[1];
        [v.0[0] - a * t.0[0], a]
    };
    let [c, d] = line(z, y[0]);
    let mut norm = vec![F::ONE];
    protect(&mut norm, z);
    let u = shifted(z);
    let eval = |p: &[F], x: E| p.iter().rev().fold(E::ZERO, |a, &b| a * x + E::from(b));
    let [e, f] = line(u, (y[1] - eval(&[c, d], u)) / eval(&norm, u));
    let p = [
        c + e * norm[0],
        d + e * norm[1] + f * norm[0],
        e + f * norm[1],
        f,
    ];
    assert_eq!([eval(&p, z), eval(&p, u)], y);
    p
}

fn set_slot(p: &mut [F], j: usize, a: [F; 4]) {
    for (row, v) in p.chunks_exact_mut(4).zip(a) {
        row[j] = v;
    }
}

// Additional lane-zero coins can match each distinct queried fourth power
// without changing either projection. The two full guards are handled later.
fn sampled_blind(p: &mut [F], z: E, xs: &[F]) {
    let mut basis = vec![F::ONE];
    protect(&mut basis, z);
    protect(&mut basis, shifted(z));
    for &x in xs {
        let t = x.exp_power_of_2(2);
        let a = -evaluate(p, x) / evaluate(&basis, t);
        for (row, &v) in p.chunks_exact_mut(4).zip(&basis) {
            row[0] += a * v;
        }
        basis.push(F::ZERO);
        for i in (1..basis.len()).rev() {
            basis[i] = basis[i - 1] - basis[i] * t;
        }
        basis[0] *= -t;
    }
}

#[test]
fn fixed_challenge_joint_mask_view() {
    let mut rng = ChaCha20Rng::from_seed([94; 32]);
    let k = coins(&mut rng);
    let tau = E::sample(&mut rng);
    let mut chi = vec![E::ONE];
    for _ in 0..7 {
        let r = E::sample(&mut rng);
        for i in 0..chi.len() {
            let h = r * chi[i];
            chi[i] -= h;
            chi.push(h);
        }
    }
    let weights: Vec<_> = [E::ONE - tau, tau]
        .into_iter()
        .flat_map(|c| chi.iter().map(move |&w| c * w))
        .collect();
    let source = opening::transpose(&weights, E::ZERO);
    let random: Vec<_> = (12..GROUPS).map(|_| E::sample(&mut rng)).collect();
    let xs: [F; QUERIES] = std::array::from_fn(|i| point(i * 1103 + 21));
    let mut delta = vec![vec![F::ZERO; D]; GROUPS];
    let mut at = [[E::ZERO; 2]; 256];
    // All local values and the shifted products stay fixed. For every
    // other column use a fresh nonzero difference at the second point.
    for i in 47..126 {
        if !(100..102).contains(&i) {
            at[i][1] = E::sample(&mut rng);
            at[128 + i][1] = (tau - E::ONE) * at[i][1] / tau;
            assert_ne!(at[i][1], E::ZERO);
        }
    }
    for (g, p) in delta.iter_mut().enumerate().take(GROUPS - 2).skip(12) {
        for (l, lane) in lanes(g).into_iter().enumerate() {
            if let Lane::Value(i) = lane {
                set_slot(p, l, lift_pair(k.z, at[i]));
            }
        }
    }
    let residual = |p: &[Vec<F>]| {
        let rows = p[12..].iter().map(Vec::as_slice).collect::<Vec<_>>();
        opening::quotient(&rows, [k.z, k.next], &source).0
    };
    let initial = residual(&delta);
    assert_eq!([initial[3], initial[7]], [E::ZERO; 2]);
    assert_ne!(initial, [E::ZERO; 8]);
    // Rows ending in 1, 2, 3 live slots give an invertible triangular
    // map into the three non-cubic coefficients at each evaluation point.
    let mut adjustment = [[E::ZERO; 2]; 3];
    for (i, t) in [k.z, k.next].into_iter().enumerate() {
        let mut r: [E; 3] = std::array::from_fn(|j| initial[j] + t * initial[4 + j]);
        for (j, g) in [55, 54, 47].into_iter().enumerate() {
            let w = source[g - 12];
            assert!(w[..j].iter().all(|x| *x == E::ZERO));
            assert_ne!(w[j], E::ZERO);
            let c = -r[j] / w[j];
            adjustment[j][i] = c;
            for (u, &a) in r.iter_mut().zip(&w) {
                *u += c * a;
            }
        }
        assert_eq!(r, [E::ZERO; 3]);
    }
    for (g, y) in [55, 54, 47].into_iter().zip(adjustment) {
        set_slot(&mut delta[g], 0, lift_pair(k.z, y));
    }
    assert_eq!(residual(&delta), [E::ZERO; 8]);
    for p in &mut delta[12..GROUPS - 2] {
        sampled_blind(p, k.z, &xs);
    }
    let (r, h) = compose(&delta, k.z, &source, &random);
    assert_eq!(r, [E::ZERO; 8]);
    assert!(h.iter().any(|&v| v != E::ZERO));
    let [a, b] = [random[GROUPS - 14].0, random[GROUPS - 13].0];
    let det = (a[0] * b[1] - b[0] * a[1]).inverse();
    for (j, v) in h.into_iter().enumerate() {
        let [c, d] = (-v).0;
        delta[GROUPS - 2][j] = (c * b[1] - d * b[0]) * det;
        delta[GROUPS - 1][j] = (a[0] * d - a[1] * c) * det;
    }
    for p in &delta[12..] {
        for &x in &xs {
            assert_eq!(evaluate(p, x), F::ZERO);
        }
    }
    let (r, h) = compose(&delta, k.z, &source, &random);
    assert_eq!(r, [E::ZERO; 8]);
    assert!(h.iter().all(|&v| v == E::ZERO));
}
