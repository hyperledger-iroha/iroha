//! For shift s, P_r[i] = T[Ri + r] s^((R-1)i). At U = x^R / s^(R-1),
//! T(x) = sum_r x^r P_r(U). The batched quotient has length N with
//! T[N-1] = 0. Its last class has degree below K-1 instead of K.
//!
//! D(U) = sum_r rho[r] P_r(U) + rho[R] U P_(R-1)(U).
//!
//! All R classes are committed before sampling rho. D has length K,
//! including the shifted term testing the shorter degree bound. Omit
//! P_0(U) when rho[0] is nonzero and recover it from D(U). The caller
//! authenticates the reconstructed row and uses T(x) to recover M(x).
//! TODO: establish the proximity and transcript bounds for this reduction.

use super::*;
use plonky2::field::polynomial::PolynomialCoeffs;

const CHUNK_RATE: usize = DEPTH - R.ilog2() as usize - K.ilog2() as usize;
const _: () = assert!(R.is_power_of_two() && K.is_power_of_two() && R * K == N && K > 1);

/// Commit to the R interleaved component pairs with fresh leaf salts.
pub(super) fn commit(t: &[E]) -> Result<Batch> {
    ensure!(t.len() == N, "wrong batched quotient length");
    ensure!(t[N - 1] == E::ZERO, "nonzero top quotient coefficient");
    let mut columns: Vec<_> = (0..2 * R)
        .map(|_| PolynomialCoeffs::new(vec![F::ZERO; K]))
        .collect();
    let step = F::coset_shift().exp_u64((R - 1) as u64);
    for (i, (row, scale)) in t.as_chunks::<R>().0.iter().zip(step.powers()).enumerate() {
        for (r, value) in row.iter().enumerate() {
            let [a, b] = FieldExtension::<2>::to_basefield_array(value);
            columns[2 * r].coeffs[i] = a * scale;
            columns[2 * r + 1].coeffs[i] = b * scale;
        }
    }
    Ok(Batch::from_stripes(columns, CHUNK_RATE, true, 0))
}

/// Draw R class weights and one independent shifted weight after commitment.
pub(super) fn draw(sponge: &mut Sponge) -> Vec<E> {
    (0..=R)
        .map(|_| sponge.get_extension_challenge::<2>())
        .collect()
}

/// Combine the components, including the shifted last class, into D.
pub(super) fn reveal(batch: &Batch, rho: &[E]) -> Result<Vec<E>> {
    ensure!(
        rho.len() == R + 1
            && batch.blinding
            && batch.degree_log == K.ilog2() as usize
            && batch.rate_bits == CHUNK_RATE
            && batch.polynomials.len() == 2 * R
            && batch.polynomials.iter().all(|p| p.len() == K),
        "wrong chunk batch or weights"
    );
    let mut out = vec![E::ZERO; K];
    for (r, pair) in batch.polynomials.chunks_exact(2).enumerate() {
        let last = r == R - 1;
        let bound = if last { K - 1 } else { K };
        if last {
            ensure!(
                pair.iter().all(|p| p.coeffs[K - 1] == F::ZERO),
                "nonzero last class padding"
            );
        }
        let real = &pair[0].coeffs;
        let imag = &pair[1].coeffs;
        for i in 0..bound {
            let value = E::from_basefield_array([real[i], imag[i]]);
            out[i] += rho[r] * value;
            if last {
                out[i + 1] += rho[R] * value;
            }
        }
    }
    Ok(out)
}

pub(super) fn evaluate(coefficients: &[E], x: F) -> E {
    coefficients.iter().rev().fold(E::ZERO, |acc, &c| {
        FieldExtension::<2>::scalar_mul(&acc, x) + c
    })
}

/// Subtract all but the first class from D(U), including the shifted term.
fn residual(x: F, tail: &[E], rho: &[E], reveal: &[E]) -> Result<E> {
    ensure!(
        tail.len() == R - 1 && rho.len() == R + 1 && reveal.len() == K,
        "wrong chunk opening dimensions"
    );
    let step = F::coset_shift().exp_u64((R - 1) as u64);
    let x_r = x.exp_power_of_2(R.ilog2() as usize);
    let u = x_r * step.inverse();
    let shifted = FieldExtension::<2>::scalar_mul(&tail[R - 2], u);
    let rest = rho[1..R].iter().zip(tail).map(|(&w, &p)| w * p).sum::<E>() + rho[R] * shifted;
    Ok(evaluate(reveal, u) - rest)
}

/// Share one inverse across all groups. If rho[0] is zero the wire must
/// contain P_0 and the remaining classes alone must account for D(U).
pub(super) fn recover(
    x: F,
    sent: &[E],
    rho: &[E],
    reveal: &[E],
    inverse: Option<E>,
) -> Result<[E; R]> {
    ensure!(rho.len() == R + 1, "wrong projection weight count");
    let skip = usize::from(rho[0] != E::ZERO);
    ensure!(
        sent.len() == R - skip && inverse.is_some() == (skip == 1),
        "wrong chunk opening shape"
    );
    let mut points = [E::ZERO; R];
    points[skip..].copy_from_slice(sent);
    let value = residual(x, &points[1..], rho, reveal)?;
    if let Some(inv) = inverse {
        points[0] = value * inv;
    }
    ensure!(
        rho[0] * points[0] == value,
        "combined chunk evaluation mismatch"
    );
    Ok(points)
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::{
        fri::oracle::SALT_SIZE, plonk::plonk_common::reduce_with_powers, util::reverse_bits,
    };

    // Exercise the full equation independently of the wire reconstruction.
    fn check(x: F, points: &[E], rho: &[E], reveal: &[E]) -> Result<E> {
        ensure!(points.len() == R, "wrong component count");
        let value = residual(x, &points[1..], rho, reveal)?;
        ensure!(rho[0] * points[0] == value, "wrong combined row");
        Ok(evaluate(points, x))
    }

    #[test]
    fn draws_independent_weights_for_all_classes_and_the_shift() {
        let mut actual = Sponge::new();
        let mut expected = Sponge::new();
        for sponge in [&mut actual, &mut expected] {
            sponge.observe_elements(&[F::ONE, F::TWO]);
        }
        let weights = draw(&mut actual);
        assert_eq!(weights.len(), R + 1);
        for weight in weights {
            assert_eq!(weight, expected.get_extension_challenge::<2>());
        }
        assert_eq!(actual.get_challenge(), expected.get_challenge());
    }

    #[test]
    fn recovery_uses_the_projection_and_handles_zero_first_weight() -> Result<()> {
        let x = F::TWO;
        let tail = [E::ONE; R - 1];
        let mut expected = [E::ONE; R];
        expected[0] = E::from_basefield_array([F::TWO, F::ONE]);
        let mut rho = [E::ZERO; R + 1];
        rho[1] = E::ONE;
        let mut disclosed = vec![E::ZERO; K];
        disclosed[0] = E::ONE;
        assert_eq!(recover(x, &expected, &rho, &disclosed, None)?, expected);
        assert!(recover(x, &tail, &rho, &disclosed, None).is_err());
        assert!(recover(x, &expected, &rho, &disclosed, Some(E::ONE)).is_err());
        disclosed[1] = E::ONE;
        assert!(recover(x, &expected, &rho, &disclosed, None).is_err());
        disclosed[1] = E::ZERO;
        rho[0] = E::from_basefield_array([F::ONE, F::TWO]);
        let inverse = Some(rho[0].inverse());
        disclosed[0] += rho[0] * expected[0];
        assert_eq!(recover(x, &tail, &rho, &disclosed, inverse)?, expected);
        assert!(recover(x, &tail[1..], &rho, &disclosed, inverse).is_err());
        assert!(recover(x, &expected, &rho, &disclosed, inverse).is_err());
        assert!(recover(x, &tail, &rho[1..], &disclosed, inverse).is_err());
        assert!(recover(x, &tail, &rho, &disclosed[1..], inverse).is_err());
        assert!(recover(x, &tail, &rho, &disclosed, None).is_err());
        assert!(recover(x, &tail, &rho, &disclosed, Some(E::ONE)).is_err());
        Ok(())
    }

    #[test]
    fn striped_rows_reconstruct_dense_quotient_and_reject_changes() -> Result<()> {
        let mut t: Vec<_> = (0..N)
            .map(|i| {
                let index = F::from_canonical_usize(i);
                E::from_basefield_array([
                    index * index + F::ONE,
                    F::from_canonical_usize(3 * i + 7),
                ])
            })
            .collect();
        assert!(commit(&t[1..]).is_err());
        assert!(commit(&t).is_err());
        t[N - 1] = E::ZERO;
        let mut batch = commit(&t)?;
        assert_eq!((R, K, CHUNK_RATE), (32, 1024, 6));
        assert_eq!(batch.polynomials.len(), 2 * R);
        assert_eq!(batch.merkle_tree.cap.0.len(), 1);
        let mut sponge = Sponge::new();
        sponge.observe_elements(&batch.merkle_tree.cap.0[0].elements);
        let rho = draw(&mut sponge);
        assert!(reveal(&batch, &rho[1..]).is_err());
        let mut disclosed = reveal(&batch, &rho)?;
        assert_eq!(disclosed.len(), K);
        let s = F::coset_shift();
        let root = F::primitive_root_of_unity(DEPTH);
        for index in [0, 1, R - 1, R, 0x1a_bcd5, (1 << DEPTH) - 1] {
            let x = s * root.exp_u64(reverse_bits(index, DEPTH) as u64);
            // Bit reversal maps each run of R source leaves to one U.
            let (row, path) = batch.open_row(index / R);
            assert_eq!(path.siblings.len(), DEPTH - R.ilog2() as usize);
            assert_eq!(row.len(), 2 * R + SALT_SIZE);
            let mut points: Vec<_> = row[..2 * R]
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(E::from_basefield_array)
                .collect();
            let expected = reduce_with_powers(&t, E::from(x));
            assert_eq!(check(x, &points, &rho, &disclosed)?, expected);
            let inverse = (rho[0] != E::ZERO).then(|| rho[0].inverse());
            let sent = &points[usize::from(inverse.is_some())..];
            let recovered = recover(x, sent, &rho, &disclosed, inverse)?;
            assert_eq!(recovered.as_slice(), points.as_slice());
            assert!(check(x, &points[1..], &rho, &disclosed).is_err());
            assert!(check(x, &points, &rho[1..], &disclosed).is_err());
            assert!(check(x, &points, &rho, &disclosed[1..]).is_err());
            for offset in [0, 1, K / 2, K - 1] {
                disclosed[offset] += E::ONE;
                assert!(check(x, &points, &rho, &disclosed).is_err());
                disclosed[offset] -= E::ONE;
            }
            for r in 0..points.len() {
                points[r] += E::ONE;
                assert!(check(x, &points, &rho, &disclosed).is_err());
                points[r] -= E::ONE;
            }
        }

        // Isolate U P_(R-1) and compute its coefficients directly from T.
        let mut weights = [E::ZERO; R + 1];
        weights[R] = E::ONE;
        let shifted = reveal(&batch, &weights)?;
        assert_eq!(shifted[0], E::ZERO);
        for i in 0..K - 1 {
            let scale = s.exp_u64(((R - 1) * i) as u64);
            assert_eq!(
                shifted[i + 1],
                FieldExtension::<2>::scalar_mul(&t[R * i + R - 1], scale)
            );
        }
        for column in 2 * (R - 1)..2 * R {
            batch.polynomials[column].coeffs[K - 1] = F::ONE;
            assert!(reveal(&batch, &rho).is_err());
            batch.polynomials[column].coeffs[K - 1] = F::ZERO;
        }
        batch.polynomials[0].coeffs.pop();
        assert!(reveal(&batch, &rho).is_err());
        batch.polynomials.pop();
        assert!(reveal(&batch, &rho).is_err());
        Ok(())
    }
}
