//! Real permutation traces and native/symbolic comparisons of the reduction.
//! All the unit calculations here stop before a public opening.
use super::*;
use crate::{B, suite};
use circuit::Transcript;
use plonky2::iop::witness::WitnessWrite;
use transcript::FIELDS;

#[test]
fn mixed_row_and_recovered_leaf_coefficients() -> Result<()> {
    let mut rng = ChaCha20Rng::from_seed([9; 32]);
    let mut ext = || E::sample(&mut rng);
    let q = fold::Claim {
        degree: std::array::from_fn(|_| ext()),
        axes: [ext(), ext()],
        weights: std::array::from_fn(|_| ext()),
        value: ext(),
    };
    let rows = std::array::from_fn::<_, BITS_ROW, _>(|_| ext());
    let r = Readout { row: &rows, q: &q };
    let theta = ext();
    let e = ext();
    let f = Factors::new(theta, e, E::ONE);
    for x in [F::ZERO, F::ONE, F::NEG_ONE, F::sample(&mut rng)] {
        let a = x * x;
        let b = a * x;
        let c = b * x;
        let p = [a, b, c, b * c];
        let [u, v, t] = f.apply(x, p);
        assert_eq!(u * v, t);
        for k in 0..4 {
            let mut wrong = p;
            wrong[k] += F::ONE;
            let [u, v, t] = f.apply(x, wrong);
            assert_ne!(u * v, t);
        }
    }
    let kernel = r.weights(0)?;
    let all = dual(0, &rows, &q.degree)?;
    let chi = equality(&q.axes);
    let mut actual = E::ZERO;
    let mut trace = [[E::ZERO; 4]; fold::COUNT];
    let mut samples = [F::ZERO; 28];
    for phase in 1..=3 {
        for j in (0..114).chain([D - 1]) {
            let values = std::array::from_fn::<_, 40, _>(|_| F::sample(&mut rng));
            actual += r.eval(phase, j, &values, kernel[j]);
            for (g, &v) in values[..WIDTHS[phase]].iter().enumerate() {
                let slot = OFFSETS[phase] - OFFSETS[1] + g;
                for k in 0..4 {
                    trace[slot][k] += E::from(v) * all[j][k];
                }
            }
            if phase == 3 && j < 112 {
                samples[j / 4] += values[28] * F::from_canonical_u8(4).inverse();
            }
        }
    }
    let expected: E = trace
        .iter()
        .zip(q.weights)
        .map(|(r, w)| w * r.iter().zip(&chi).map(|(a, b)| *a * *b).sum::<E>())
        .sum();
    let pads = fold::pack(samples);
    let off: E = q
        .axes
        .into_iter()
        .enumerate()
        .map(|(i, x)| {
            let a = pads[2 * i];
            let b = pads[2 * i + 1];
            x * (a + b * x) - (a + b) * E::TWO.inverse()
        })
        .sum();
    assert_eq!(actual, expected + off);
    Ok(())
}

#[test]
fn two_independent_replays_bind_all_terminal_coordinates() -> Result<()> {
    let mut b = B::new(suite::config());
    let mut pw = PartialWitness::new();
    let mut expected = Vec::new();
    let mut actual = Vec::new();
    let mut rng = ChaCha20Rng::from_seed([202; 32]);
    for len in [11, 17] {
        // This is a transcript differential test. These inputs are field
        // values, not serialized proofs or wallet records.
        let prefix = (0..len).map(|_| F::sample(&mut rng)).collect::<Vec<_>>();
        let digest = std::array::from_fn(|_| {
            F::from_canonical_u64(F::sample(&mut rng).to_canonical_u64() >> 16)
        });
        let mut ext = || E::sample(&mut rng);
        let roots = std::array::from_fn(|_| E::from(ext().0[0]));
        let row = std::array::from_fn::<_, BITS_ROW, _>(|_| ext());
        let q = fold::Claim {
            degree: std::array::from_fn(|_| ext()),
            axes: [ext(), ext()],
            weights: std::array::from_fn(|_| ext()),
            value: ext(),
        };
        let tape = std::array::from_fn::<_, FIELDS, _>(|_| ext());
        let mut native = Fs::new();
        native.observe_elements(&prefix);
        let hash = digest.map(E::from);
        assert!(
            transcript::read(&mut native.clone(), &roots, &row, &q, &hash, &tape[1..]).is_err()
        );
        let mut long = tape.to_vec();
        long.push(E::ZERO);
        assert!(transcript::read(&mut native.clone(), &roots, &row, &q, &hash, &long).is_err());
        let mut extra = native.clone();
        let mut bound = roots;
        bound[11] += E::ONE;
        let altered = transcript::read(&mut extra, &bound, &row, &q, &hash, &tape)?;
        let out = transcript::read(&mut native, &roots, &row, &q, &hash, &tape)?;
        assert_ne!(altered.coins.theta, out.coins.theta);
        let mut symbolic = Transcript::new(&mut b);
        let pre = b.add_virtual_targets(len);
        pw.set_target_arr(&pre, &prefix)?;
        symbolic.observe_elements(&pre);
        let targets = b.add_virtual_targets(8);
        pw.set_target_arr(&targets, &digest)?;
        let h = std::array::from_fn(|i| {
            b.range_check(targets[i], 48);
            b.convert_to_ext(targets[i])
        });
        let mut alloc = |vs: &[E]| -> Result<Vec<circuit::Ext>> {
            let t = b.add_virtual_extension_targets(vs.len());
            pw.set_extension_targets(&t, vs)?;
            Ok(t)
        };
        let roots = alloc(&roots)?.try_into().unwrap();
        let row = alloc(&row)?;
        let q = fold::Claim {
            degree: alloc(&q.degree)?.try_into().unwrap(),
            axes: alloc(&q.axes)?.try_into().unwrap(),
            weights: alloc(&q.weights)?.try_into().unwrap(),
            value: alloc(&[q.value])?[0],
        };
        let tape = alloc(&tape)?;
        let v = transcript::read(
            &mut linear::Recursive(&mut b, &mut symbolic),
            &roots,
            &row,
            &q,
            &h,
            &tape,
        )?;
        expected.push(out.coins.theta);
        expected.extend(out.coins.address);
        expected.extend(out.point);
        expected.extend(out.u);
        expected.extend(out.mix);
        expected.push(out.answer);
        expected.extend(native.get_n_extension_challenges::<2>(4));
        actual.push(v.coins.theta);
        actual.extend(v.coins.address);
        actual.extend(v.point);
        actual.extend(v.u);
        actual.extend(v.mix);
        actual.push(v.answer);
        actual.extend(symbolic.get_n_extension_challenges(&mut b, 4));
    }
    let gates = b.num_gates();
    let data = b.build_with_options::<suite::Config>(false);
    let w = generate_partial_witness(pw, &data.prover_only, &data.common)?;
    assert_eq!(actual.len(), 180);
    assert_eq!(w.get_extension_targets(&actual), expected);
    eprintln!(
        "power_arithmetic=ok slots=2 matched=180 gates={gates} includes_authentication=false"
    );
    Ok(())
}

#[test]
fn mixed_final_equation_checks_roots_and_leaf() -> Result<()> {
    let mut rng = ChaCha20Rng::from_seed([139; 32]);
    let blind = Blind::fresh()?;
    let digest = blind.commit(&[0; FINGERPRINT]);
    assert_ne!(digest, blind.commit(&[1; FINGERPRINT]));
    let roots = std::array::from_fn(|_| Digest {
        elements: std::array::from_fn(|_| F::sample(&mut rng)),
    });
    let mut ext = || E::sample(&mut rng);
    let cell = Cell {
        u: [ext(), ext()],
        v: [ext(), ext()],
        t: ext(),
    };
    let leaf = ext();
    let point = std::array::from_fn(|_| ext());
    let u =
        std::array::from_fn(|i| cell.u[i] + point.iter().copied().product::<E>() * blind.pad[i]);
    let mix = std::array::from_fn(|_| ext());
    let right = u
        .into_iter()
        .chain(roots.into_iter().flat_map(|h| h.elements.map(E::from)))
        .chain([leaf])
        .zip(mix)
        .map(|(a, r)| a * r)
        .sum::<E>();
    let query = Query {
        coins: Coins {
            theta: ext(),
            address: std::array::from_fn(|_| ext()),
        },
        point,
        u,
        mix,
        answer: right + u[0] * cell.v[0] + u[1] * cell.v[1] - cell.t + blind.mask_at(&point),
    };
    compare(&query, &blind, cell, roots, leaf)?;
    for k in 0..12 {
        let mut bad = roots;
        bad[k / 4].elements[k % 4] += F::ONE;
        assert!(compare(&query, &blind, cell, bad, leaf).is_err());
    }
    assert!(compare(&query, &blind, cell, roots, leaf + E::ONE).is_err());
    for i in 0..5 {
        let mut bad = cell;
        match i {
            0 | 1 => bad.u[i] += E::ONE,
            2 | 3 => bad.v[i - 2] += E::ONE,
            _ => bad.t += E::ONE,
        }
        assert!(compare(&query, &blind, bad, roots, leaf).is_err());
    }
    Ok(())
}
