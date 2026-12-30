//! Fresh tails mask the source rows at the sampled base-field points.
//! The two coordinates of the response pad are committed with the third
//! phase, before either the opening point or batching weights are drawn.
//! No seed, unmasked row or random tail is part of the transmitted frame.

use super::*;
use plonky2::field::polynomial::PolynomialCoeffs;
use zeroize::Zeroizing;

// Rejection sample whole canonical words. The bound is local and independent
// of both the witness and the verifier's choices.
fn sample(out: &mut [F]) -> Result<()> {
    let mut entropy = Zeroizing::new(vec![0u8; (out.len() + 32) * 8]);
    getrandom::fill(&mut entropy).map_err(|_| anyhow::anyhow!("mask entropy unavailable"))?;
    let mut draws = entropy.as_chunks::<8>().0.iter().filter_map(|w| {
        let x = u64::from_le_bytes(*w);
        (x < F::ORDER).then(|| F::from_canonical_u64(x))
    });
    for value in out {
        *value = draws.next().context("mask sampling exhausted")?;
    }
    Ok(())
}

fn mask(phase: usize, columns: &[PolynomialCoeffs<F>]) -> Result<Vec<PolynomialCoeffs<F>>> {
    let width = *WIDTHS.get(phase).context("unexpected PLONK phase")?;
    ensure!(
        columns.len() == width && columns.iter().all(|p| p.len() == N),
        "invalid private input shape"
    );
    // Pad the N + TAIL coefficients to a power of two for the striped FFT.
    let length = 2 * N;
    let mut hidden = Vec::with_capacity(width + 2);
    for column in columns {
        let mut values = vec![F::ZERO; length];
        values[..N].copy_from_slice(&column.coeffs);
        sample(&mut values[N..N + TAIL])?;
        hidden.push(PolynomialCoeffs::new(values));
    }
    if phase == 2 {
        for _ in 0..2 {
            let mut pad = vec![F::ZERO; length];
            // M = M_low + X^N M_high, with M_low of length N-1 and
            // M_high of length TAIL-1. The omitted degree is essential.
            sample(&mut pad[..N - 1])?;
            sample(&mut pad[N..N + TAIL - 1])?;
            hidden.push(PolynomialCoeffs::new(pad));
        }
    }
    Ok(hidden)
}

pub(super) fn commit(phase: usize, columns: &[PolynomialCoeffs<F>]) -> Result<Batch> {
    let hidden = mask(phase, columns)?;
    let rate = DEPTH - hidden[0].len().ilog2() as usize;
    Ok(Batch::from_stripes(hidden, rate, true, 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::hash::merkle_proofs::verify_merkle_proof;

    #[test]
    fn masked_sources_keep_the_low_slice_and_freshen_every_high_slice() -> Result<()> {
        let mut input = vec![PolynomialCoeffs::new(vec![F::TWO; N]); WIDTHS[2]];
        let first = mask(2, &input)?;
        let second = mask(2, &input)?;
        assert_eq!(first.len(), WIDTHS[2] + 2);
        for (i, (a, b)) in first.iter().zip(&second).enumerate() {
            assert_eq!(a.len(), 2 * N);
            assert_ne!(a.coeffs[N..2 * N], b.coeffs[N..2 * N]);
            if i < WIDTHS[2] {
                assert_eq!(&a.coeffs[..N], input[i].coeffs.as_slice());
                assert!(a.coeffs[N + TAIL..].iter().all(Field::is_zero));
            } else {
                assert!(a.coeffs[N + TAIL - 1..].iter().all(Field::is_zero));
                assert_eq!(a.coeffs[N - 1], F::ZERO);
                assert_eq!(b.coeffs[N - 1], F::ZERO);
            }
        }
        assert_ne!(first[WIDTHS[2]], first[WIDTHS[2] + 1]);
        assert!(commit(3, &input).is_err());
        assert!(commit(0, &input).is_err());
        input[0].coeffs.pop();
        assert!(commit(2, &input).is_err());
        Ok(())
    }

    // Check every position in a 64-leaf group and straddle streams, stripes and
    // the final leaf. An independent Horner evaluation fixes the leaf value.
    #[test]
    fn private_groups_recover_exact_masked_rows_and_merkle_paths() -> Result<()> {
        use plonky2::util::reverse_bits;
        {
            let log = LOG_N + 1;
            let mut coeffs = vec![F::ZERO; 1 << log];
            sample(&mut coeffs[..N + TAIL])?;
            let tree =
                Batch::from_stripes(vec![PolynomialCoeffs::new(coeffs)], DEPTH - log, true, 0);
            let omega = F::primitive_root_of_unity(DEPTH);
            for i in (0..64).chain([64, 255, 256, (1 << log) - 1, 1 << log, (1 << DEPTH) - 1]) {
                let x = F::coset_shift() * omega.exp_u64(reverse_bits(i, DEPTH) as u64);
                let (row, path) = tree.open_row(i);
                assert_eq!(row[0], tree.polynomials[0].eval(x));
                assert_eq!(row.len(), 5);
                assert_eq!(path.siblings.len(), DEPTH);
                verify_merkle_proof::<F, H>(row, i, tree.merkle_tree.cap.0[0], &path)?;
            }
        }
        Ok(())
    }
}
