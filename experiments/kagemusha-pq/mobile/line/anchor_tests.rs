//! Differential checks with genuine phase commitments. Only diagnostic
//! arithmetic is exercised. No substitute public proof is generated.
use super::*;
use crate::{B, suite};
use circuit::Transcript;
use plonky2::{field::types::Sample, iop::witness::WitnessWrite};
use rand::{SeedableRng, rngs::ChaCha20Rng};

#[test]
fn inverse_weights_match_dense_low_and_high_coefficients() -> Result<()> {
    let mut rng = ChaCha20Rng::from_seed([27; 32]);
    let g = std::array::from_fn(|_| E::sample(&mut rng));
    let rows = std::array::from_fn::<_, BITS_ROW, _>(|_| E::sample(&mut rng));
    let low = equality(&rows);
    let inner = equality(&g[..DEPTH]);
    let outer = equality(&g[DEPTH..]);
    let scale = E::from(F::from_canonical_usize(SIZE).inverse());
    assert!(dual(BLOCKS, &rows, &g).is_err());
    assert!(dual(0, &rows[1..], &g).is_err());
    let eval = |p: &[E], x: E| p.iter().rev().fold(E::ZERO, |a, &b| a * x + b);
    for b in [0, 1, 37, BLOCKS - 1] {
        let w = dual(b, &rows, &g)?;
        for i in [0, 1, 2, 3, D / 2, D - 1] {
            let u = E::from(point(b * D + i).inverse());
            let a = scale * eval(&low, u.exp_power_of_2(2));
            let high = scale * eval(&inner, u) * (eval(&outer, u.exp_power_of_2(DEPTH)) - outer[0]);
            assert_eq!(w[i], [a * u, a * u * u, a * u * u * u, high]);
        }
    }
    Ok(())
}

fn panel(phase: usize, rng: &mut ChaCha20Rng) -> Result<Panel> {
    let raw = (0..[0, 53, 10, 16][phase])
        .map(|_| PolynomialCoeffs::new((0..N).map(|_| F::sample(rng)).collect()))
        .collect::<Vec<_>>();
    Panel::commit(phase, &raw)
}

#[test]
fn two_real_triples_reduce_to_the_same_native_and_symbolic_queries() -> Result<()> {
    let mut rng = ChaCha20Rng::from_seed([32; 32]);
    let mut b = B::new(suite::config());
    let mut pw = PartialWitness::new();
    let mut expected = vec![];
    let mut actual = vec![];
    let wires = panel(1, &mut rng)?;
    let products = panel(2, &mut rng)?;
    for length in [3, 12] {
        // A new quotient phase supplies fresh one-use lane-zero pads.
        let last = panel(3, &mut rng)?;
        let private = [&wires, &products, &last];
        let roots = private.map(Panel::root);
        let bound = std::array::from_fn(|i| E::from(roots[i / 4].elements[i % 4]));
        let mut polys = vec![&[][..]; OFFSETS[1]];
        for p in &private {
            polys.extend(p.polynomials.iter().map(Vec::as_slice));
        }
        let mut q = Obligation {
            point: std::array::from_fn(|_| E::sample(&mut rng)),
            value: E::ZERO,
        };
        let cols = equality(&q.point[BITS_ROW..]);
        let (trace, pads) = fold::witness(&polys, &q)?;
        let pack = &polys[GROUPS - 1];
        let block = Block::make(&last, 0)?;
        let mut stream = Stream::new();
        let guard = std::array::from_fn(|_| E::sample(&mut rng));
        let w = dual(0, &q.point[..BITS_ROW], &guard)?;
        assert!(stream.absorb(1, 3, &block, &w).is_err());
        assert!(Block::make(&last, BLOCKS).is_err());
        assert!(last.block_salts(BLOCKS).is_err());
        let first = Block::make(&wires, 0)?;
        let middle = Block::make(&products, 0)?;
        assert!(stream.absorb(0, 1, &middle, &w).is_err());
        stream.absorb(0, 1, &first, &w)?;
        assert!(stream.absorb(0, 1, &first, &w).is_err());
        assert!(stream.absorb(0, 2, &middle, &w[1..]).is_err());
        stream.absorb(0, 2, &middle, &w)?;
        stream.absorb(0, 3, &block, &w)?;
        assert_eq!(stream.pads, pads);
        assert_eq!(pack.len(), D);
        drop((first, middle, block));
        for (j, row) in trace.iter().enumerate() {
            for (slot, &v) in lanes(j + OFFSETS[1])[1..].iter().zip(row) {
                if let Lane::Value(i) = *slot {
                    q.value += cols[i] * v;
                }
            }
        }
        direct(&polys, &q)?;
        let prefix = (0..length).map(|_| F::sample(&mut rng)).collect::<Vec<_>>();
        let mut c = Fs::new();
        c.observe_elements(&prefix);
        let tape = fold::prover(&c, &bound, &q, &trace, &pads)?;
        let mut native = c.clone();
        let claim = fold::reduce(&mut native, &bound, &q, &tape)?;
        fold::finish(&claim, &trace, &pads)?;
        assert!(stream.finish(roots, &claim).is_err());
        assert!(fold::reduce(&mut c.clone(), &bound, &q, &tape[1..]).is_err());
        let mut too_long = tape.to_vec();
        too_long.push(E::ZERO);
        assert!(fold::reduce(&mut c.clone(), &bound, &q, &too_long).is_err());
        for j in 0..fold::SENT {
            for k in 0..2 {
                let mut wrong = tape;
                wrong[j].0[k] += F::ONE;
                let check = fold::reduce(&mut c.clone(), &bound, &q, &wrong)?;
                assert!(fold::finish(&check, &trace, &pads).is_err());
            }
        }
        for j in 0..3 {
            let mut wrong = bound;
            wrong[4 * j] += E::ONE;
            let check = fold::reduce(&mut c.clone(), &wrong, &q, &tape)?;
            assert!(fold::finish(&check, &trace, &pads).is_err());
        }
        let mut changed = trace;
        changed[fold::COUNT - 1][3] = E::ONE;
        assert!(fold::finish(&claim, &changed, &pads).is_err());
        for i in 0..fold::SENT {
            let mut wrong = pads;
            wrong[i] += E::ONE;
            assert!(fold::finish(&claim, &trace, &wrong).is_err());
        }

        let mut symbolic = Transcript::new(&mut b);
        let obs = b.add_virtual_targets(length);
        pw.set_target_arr(&obs, &prefix)?;
        symbolic.observe_elements(&obs);
        let mut alloc = |values: &[E]| -> Result<Vec<circuit::Ext>> {
            let targets = b.add_virtual_extension_targets(values.len());
            pw.set_extension_targets(&targets, values)?;
            Ok(targets)
        };
        let roots2 = alloc(&bound)?.try_into().unwrap();
        let q2 = Obligation {
            point: alloc(&q.point)?.try_into().unwrap(),
            value: alloc(&[q.value])?[0],
        };
        let tape2 = alloc(&tape)?;
        let out = fold::reduce(
            &mut linear::Recursive(&mut b, &mut symbolic),
            &roots2,
            &q2,
            &tape2,
        )?;
        expected.extend(claim.degree);
        expected.extend(claim.axes);
        expected.extend(claim.weights);
        expected.push(claim.value);
        expected.extend(native.get_n_extension_challenges::<2>(4));
        actual.extend(out.degree);
        actual.extend(out.axes);
        actual.extend(out.weights);
        actual.push(out.value);
        actual.extend(symbolic.get_n_extension_challenges(&mut b, 4));
    }
    let gates = b.num_gates();
    let data = b.build_with_options::<suite::Config>(false);
    let w = generate_partial_witness(pw, &data.prover_only, &data.common)?;
    assert_eq!(actual.len(), 204);
    assert_eq!(w.get_extension_targets(&actual), expected);
    eprintln!(
        "full_domain_arithmetic=ok slots=2 matched=204 gates={gates} includes_authentication=false"
    );
    Ok(())
}

#[test]
fn complete_permutation_oracle_binds_last_block_and_salts() -> Result<()> {
    let mut rng = ChaCha20Rng::from_seed([245; 32]);
    let p = panel(2, &mut rng)?;
    let mut hashes = [Digest::ZERO; BLOCKS];
    for (i, hash) in hashes.iter_mut().enumerate() {
        let mut block = Block::make(&p, i)?;
        *hash = block.digest(2)?;
        if i == BLOCKS - 1 {
            block.columns[0][D - 1] += F::ONE;
            assert_ne!(block.digest(2)?, *hash);
            block.columns[0][D - 1] -= F::ONE;
            block.salts[tree::GROUP][SALT - 1] += F::ONE;
            assert_ne!(block.digest(2)?, *hash);
            block.salts[tree::GROUP][SALT - 1] -= F::ONE;
            assert_eq!(block.digest(2)?, *hash);
            block.columns[0].pop();
            assert!(block.digest(2).is_err());
        }
    }
    let mut wrong = hashes;
    wrong.swap(0, BLOCKS - 1);
    assert_ne!(compress(&mut wrong), p.root());
    assert_eq!(compress(&mut hashes), p.root());
    Ok(())
}

#[test]
fn all_quartet_means_contribute_to_the_projection_pads() {
    for i in 0..28 {
        let mut unit = [F::ZERO; 28];
        unit[i] = F::ONE;
        let pads = fold::pack(unit);
        for (j, x) in pads.iter().enumerate() {
            for k in 0..2 {
                assert_eq!(x.0[k], if i % 8 == 2 * j + k { F::ONE } else { F::ZERO });
            }
        }
    }
}
