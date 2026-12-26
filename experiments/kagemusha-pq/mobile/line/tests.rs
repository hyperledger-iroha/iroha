//! Arithmetic differential tests only. No mock proof or wallet data.
use super::*;
use crate::{B, suite};
use circuit::{Ext, Transcript};
use linear::{Functional, SENT};
use plonky2::{field::types::Sample, iop::witness::WitnessWrite};
use rand::{SeedableRng, rngs::ChaCha20Rng};

fn allocate(b: &mut B, pw: &mut PartialWitness<F>, v: &[E]) -> Result<Vec<Ext>> {
    let xs = b.add_virtual_extension_targets(v.len());
    pw.set_extension_targets(&xs, v)?;
    Ok(xs)
}

fn test_coins(z: E) -> Coins<E> {
    Coins::native(z, &[F::ONE; 2], &[F::ONE; 2], &[F::ONE; 2])
}

#[test]
fn factorization_and_all_normalization_denominators() -> Result<()> {
    let mut rng = ChaCha20Rng::from_seed([69; 32]);
    let seed = Fs::new();
    let z = E::sample(&mut rng);
    let k = test_coins(z);
    let a = std::array::from_fn::<_, BITS_ROW, _>(|i| {
        let left = z.exp_power_of_2(i);
        (left, k.next.exp_power_of_2(i) - left)
    });
    for n in 0..=BITS_ROW {
        let v = (0..(1 << n))
            .map(|_| E::sample(&mut rng))
            .collect::<Vec<_>>();
        let p = restrict(&v, &a[..n]);
        assert!(p[n + 1..].iter().all(|&x| x == E::ZERO));
        for rho in [E::ZERO, E::ONE, E::sample(&mut rng)] {
            let mut weights = vec![E::ONE];
            for &(origin, step) in &a[..n] {
                let alpha = origin + rho * step;
                for i in 0..weights.len() {
                    weights.push(weights[i] * alpha);
                }
            }
            let val = p.iter().rev().fold(E::ZERO, |t, &h| t * rho + h);
            assert_eq!(val, v.iter().zip(weights).map(|(&x, w)| x * w).sum::<E>());
        }
    }
    let mut t = Terminal {
        u: E::sample(&mut rng),
        v: E::sample(&mut rng),
        answer: E::sample(&mut rng),
        coeff: vec![],
        axes: std::array::from_fn(|_| E::sample(&mut rng)),
    };
    let mut high: [E; HIGH] = std::array::from_fn(|_| E::sample(&mut rng));
    let mut c = seed.clone();
    c.observe_extension_elements::<2>(
        &TAG.iter()
            .map(|&x| E::from(F::from_canonical_u8(x)))
            .collect::<Vec<_>>(),
    );
    c.observe_extension_elements::<2>(&high);
    let rho = c.get_extension_challenge::<2>();
    let sum: E = high.iter().copied().sum();
    let h0 = (t.answer - t.v * sum) / (t.u + t.v);
    let mut p = high.iter().rev().fold(E::ZERO, |v, &h| v * rho + h) * rho + h0;
    let q = reduce(&mut seed.clone(), k, &t, &high)?;
    for (i, (left, delta)) in a.iter().copied().enumerate() {
        let x = left + rho * delta;
        p /= E::ONE + x;
        assert_eq!(q.point[i], x / (E::ONE + x));
        assert_eq!(left + ((-E::ONE - left) / delta) * delta, -E::ONE);
    }
    assert_eq!(q.value, p);
    assert_eq!(&q.point[15..], &t.axes);
    for i in 0..HIGH {
        for j in 0..2 {
            high[i].0[j] += F::ONE;
            let altered = reduce(&mut seed.clone(), k, &t, &high)?;
            assert_ne!(altered.point[..15], q.point[..15]);
            high[i].0[j] -= F::ONE;
        }
    }
    assert!(reduce(&mut seed.clone(), k, &t, &high[..14]).is_err());
    let mut extra = high.to_vec();
    extra.push(E::ZERO);
    assert!(reduce(&mut seed.clone(), k, &t, &extra).is_err());
    let mut bad = k;
    bad.z = -E::ONE;
    bad.next = bad.z;
    assert!(reduce(&mut seed.clone(), bad, &t, &high).is_err());
    let before = t.axes[0];
    t.axes[0] = E::ONE;
    assert!(reduce(&mut seed.clone(), k, &t, &high).is_err());
    t.axes[0] = before;
    t.v = -t.u;
    assert!(reduce(&mut seed.clone(), k, &t, &high).is_err());
    Ok(())
}

#[test]
fn two_transcripts_reach_the_same_native_and_symbolic_obligations() -> Result<()> {
    let mut b = B::new(suite::config());
    let mut pw = PartialWitness::new();
    let mut actual = Vec::new();
    let mut expected = Vec::new();
    let mut rng = ChaCha20Rng::from_seed([103; 32]);
    // Test each occupied slot including low and highest row, with independent
    // seeds and sponge prefixes on opposite sides of the absorption rate.
    let mut polys = vec![vec![F::ZERO; D]; GROUPS];
    let mut assigned = 0;
    for (g, p) in polys.iter_mut().enumerate().skip(12) {
        for (l, slot) in lanes(g).into_iter().enumerate() {
            if slot == Lane::Pad {
                continue;
            }
            if let Lane::Value(_) = slot {
                assigned += 1;
            }
            for n in [0, 1, 2, 7, 257, 1024, N - 2, N - 1] {
                p[4 * n + l] = F::sample(&mut rng);
            }
        }
    }
    assert_eq!(assigned, 207);
    let columns = polys.iter().map(Vec::as_slice).collect::<Vec<_>>();
    assert!(sources(&columns[..GROUPS - 1]).is_err());
    let mut short = columns.clone();
    short[15] = &short[15][..D - 4];
    assert!(sources(&short).is_err());
    for len in [5, 17] {
        let k = test_coins(E::sample(&mut rng));
        let mut values = [[E::ZERO; 256]; 2];
        for (i, l, p) in sources(&columns)? {
            for (v, x) in values.iter_mut().zip([k.z, k.next]) {
                for n in [0, 1, 2, 7, 257, 1024, N - 2, N - 1] {
                    v[i] += E::from(p[4 * n + l]) * x.exp_u64(n as u64);
                }
            }
        }
        let mut weights: [E; 126] = std::array::from_fn(|_| E::sample(&mut rng));
        weights[..47].fill(E::ZERO);
        let rhs = weights.iter().zip(values[0]).map(|(&w, y)| w * y).sum();
        let f = Functional {
            weights,
            rhs,
            targets: [E::ZERO; 10],
        };
        let mut msg = vec![E::ZERO; SENT];
        msg[100..102].copy_from_slice(&values[1][100..102]);
        let prefix = (0..len).map(|_| F::sample(&mut rng)).collect::<Vec<_>>();
        let mut c = Fs::new();
        c.observe_elements(&prefix);
        endpoint::prove(&c, k, &f, &mut msg, &columns)?;
        let mut t = endpoint::bind(&mut c, &f, &msg)?;
        assert_eq!(equality(&t.axes), t.coeff);
        let before = c.clone().get_n_challenges(4);
        audit(&c, k, &t, &columns)?;
        let mut high = message(&columns, &t, k)?;
        let mut replay = c.clone();
        let q = reduce(&mut replay, k, &t, &high)?;
        direct(&columns, &q)?;
        assert_eq!(before, c.clone().get_n_challenges(4));
        high[14] += E::ONE;
        let bad = reduce(&mut c.clone(), k, &t, &high)?;
        assert!(direct(&columns, &bad).is_err());
        high[14] -= E::ONE;
        t.answer += E::ONE;
        assert!(message(&columns, &t, k).is_err());
        let mut symbolic = Transcript::new(&mut b);
        let start = b.add_virtual_targets(len);
        pw.set_target_arr(&start, &prefix)?;
        symbolic.observe_elements(&start);
        let f2 = Functional {
            weights: allocate(&mut b, &mut pw, &weights)?.try_into().unwrap(),
            rhs: allocate(&mut b, &mut pw, &[rhs])?[0],
            targets: [b.zero_extension(); 10],
        };
        let z = allocate(&mut b, &mut pw, &[k.z])?[0];
        let k2 = Coins::recursive(&mut b, z, &start[..2], &start[..2], &start[..2]);
        let msg2 = allocate(&mut b, &mut pw, &msg)?;
        let high2 = allocate(&mut b, &mut pw, &high)?;
        let mut rec = linear::Recursive(&mut b, &mut symbolic);
        let bound = endpoint::bind(&mut rec, &f2, &msg2)?;
        let q2 = reduce(&mut rec, k2, &bound, &high2)?;
        expected.extend(q.point);
        expected.push(q.value);
        expected.extend(replay.get_n_extension_challenges::<2>(4));
        actual.extend(q2.point);
        actual.push(q2.value);
        actual.extend(symbolic.get_n_extension_challenges(&mut b, 4));
    }
    let gates = b.num_gates();
    let data = b.build_with_options::<suite::Config>(false);
    let w = generate_partial_witness(pw, &data.prover_only, &data.common)?;
    assert_eq!(actual.len(), 56);
    assert_eq!(w.get_extension_targets(&actual), expected);
    eprintln!("line_arithmetic=ok slots=2 matched=56 gates={gates} includes_authentication=false");
    Ok(())
}
