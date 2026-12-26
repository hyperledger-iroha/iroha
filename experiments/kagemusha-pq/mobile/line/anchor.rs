//! Private check of a coefficient claim against the three phase roots.
//! Each complete subtree defines coefficients by interpolation. Disclosing
//! the rows would disclose the private inputs. No witness leaves the prover.
//! TODO: give both recursive slots a zero-knowledge proof of this relation
//! or an equivalent commitment opening within 1,880 bytes.
use super::*;
use plonky2::fri::striped::{coset_fft_in_leaf_order, coset_twiddles};

const DEPTH: usize = D.ilog2() as usize;
const OUTER: usize = BITS - DEPTH;
const WORDS: usize = D * (GROUPS - OFFSETS[1] + 3 * SALT) + 3 * OUTER * 4;
const _: () = assert!(D == 4 * N && DEPTH == 17 && OUTER == 6);
const _: () = assert!(WORDS * 8 == 88_080_960);

/// No codec, display or public-opening interface.
struct Block {
    columns: Vec<Vec<F>>,
    salts: Vec<[F; SALT]>,
    siblings: [Digest; OUTER],
}

impl Block {
    fn make(panel: &Panel) -> Result<Self> {
        let path = panel.open(0)?;
        ensure!(path.siblings.len() == BITS);
        let roots = coset_twiddles(DEPTH, F::coset_shift());
        let columns = panel
            .polynomials
            .par_iter()
            .map(|p| {
                let mut v = p.clone();
                coset_fft_in_leaf_order(&mut v, &roots);
                v
            })
            .collect();
        Ok(Self {
            columns,
            salts: panel.first_salts()?,
            siblings: path.siblings[DEPTH..].try_into()?,
        })
    }

    /// Bind every word including packing blinds and zero-weight groups.
    /// The first aligned block always has six right siblings.
    fn authenticate(&self, phase: usize, root: Digest) -> Result<()> {
        ensure!((1..=3).contains(&phase));
        let width = WIDTHS[phase];
        ensure!(self.columns.len() == width && self.salts.len() == D);
        ensure!(self.columns.iter().all(|v| v.len() == D));
        let mut leaves: Vec<_> = (0..D)
            .into_par_iter()
            .map(|i| {
                let mut row = [F::ZERO; WIDTHS[1] + SALT];
                for (x, col) in row.iter_mut().zip(&self.columns) {
                    *x = col[i];
                }
                row[width..width + SALT].copy_from_slice(&self.salts[i]);
                H::hash_leaf(&row[..width + SALT])
            })
            .collect();
        // Reduce whole levels independently of Tree's cached checkpoints.
        while leaves.len() > 1 {
            leaves = leaves
                .par_chunks_exact(2)
                .map(|c| H::two_to_one(c[0], c[1]))
                .collect();
        }
        let computed = self
            .siblings
            .iter()
            .fold(leaves[0], |a, &b| H::two_to_one(a, b));
        ensure!(computed == root, "private coset root mismatch");
        Ok(())
    }
}

/// Transpose the inverse coset transform. For index j let u=1/x_j.
/// Each row-bit factor is (1-r)+r u^(4*2^k). Only three nonzero
/// lane weights are needed. Four adjacent leaves share the same u^4.
fn dual(point: &[E]) -> Result<Vec<[E; 3]>> {
    ensure!(point.len() == BITS_ROW);
    let step = F::primitive_root_of_unity(DEPTH).inverse();
    let mut x = F::coset_shift().inverse();
    let mut inverse = vec![F::ZERO; D];
    for j in 0..D {
        inverse[reverse_bits(j, DEPTH)] = x;
        x *= step;
    }
    let scale = E::from(F::from_canonical_usize(D).inverse());
    let mut weights = vec![[E::ZERO; 3]; D];
    weights
        .par_chunks_exact_mut(4)
        .zip_eq(inverse.par_chunks_exact(4))
        .for_each(|(w, x)| {
            let mut p = x[0].exp_power_of_2(2);
            let mut v = scale;
            for &r in point {
                v *= E::ONE - r + r * E::from(p);
                p *= p;
            }
            for (row, &u) in w.iter_mut().zip(x) {
                let u = E::from(u);
                let first = v * u;
                let second = first * u;
                *row = [first, second, second * u];
            }
        });
    Ok(weights)
}

/// The checker needs no coefficient array, mask seed, FRI proof or leaf
/// beyond the authenticated coset. Lane zero has public weight zero.
fn check_phase(
    phase: usize,
    root: Digest,
    block: &Block,
    rows: &[[E; 3]],
    cols: &[E],
) -> Result<E> {
    ensure!(rows.len() == D && cols.len() == 256);
    block.authenticate(phase, root)?;
    let parts = block
        .columns
        .par_iter()
        .enumerate()
        .map(|(j, values)| {
            let labels = lanes(OFFSETS[phase] + j);
            let mut dots = [E::ZERO; 3];
            for (w, &v) in rows.iter().zip(values) {
                for k in 0..3 {
                    dots[k].0[0] += w[k].0[0] * v;
                    dots[k].0[1] += w[k].0[1] * v;
                }
            }
            let mut sum = E::ZERO;
            for (lane, dot) in labels[1..].iter().zip(dots) {
                if let Lane::Value(i) = *lane {
                    sum += cols[i] * dot;
                }
            }
            sum
        })
        .collect::<Vec<_>>();
    Ok(parts.into_iter().sum())
}

/// Stream one phase at a time. Compare the three answers individually
/// to the coefficient-domain computation, then check their sum directly.
pub(super) fn check(
    private: [&Panel; 3],
    roots: [Digest; 3],
    q: &Obligation<E>,
    expected: [E; 3],
) -> Result<()> {
    let rows = dual(&q.point[..BITS_ROW])?;
    let cols = equality(&q.point[BITS_ROW..]);
    let mut total = E::ZERO;
    for i in 0..3 {
        let block = Block::make(private[i])?;
        let value = check_phase(i + 1, roots[i], &block, &rows, &cols)?;
        ensure!(value == expected[i], "phase evaluation differs");
        total += value;
    }
    ensure!(total == q.value, "authenticated coset sum differs");
    eprintln!(
        "private_cosets=ok roots=3 rows_per_root={D} witness_bytes={} exported_bytes=0 public_authentication_pending=true",
        WORDS * 8
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::field::types::Sample;
    use rand::{SeedableRng, rngs::ChaCha20Rng};

    #[test]
    fn inverse_kernel_matches_dense_rows_in_leaf_order() -> Result<()> {
        let mut rng = ChaCha20Rng::from_seed([134; 32]);
        let mut r = [E::ZERO; BITS_ROW];
        assert!(dual(&r[1..]).is_err());
        for round in 0..3 {
            match round {
                0 => (),
                1 => r.fill(E::ONE),
                _ => r = std::array::from_fn(|_| E::sample(&mut rng)),
            }
            let weights = dual(&r)?;
            let dense = equality(&r);
            let scale = E::from(F::from_canonical_usize(D).inverse());
            for i in [0, 1, 2, 3, 4, 79, D / 2, D - 1] {
                let u = E::from(point(i).inverse());
                let v = dense
                    .iter()
                    .rev()
                    .fold(E::ZERO, |s, &c| s * u.exp_power_of_2(2) + c)
                    * scale;
                assert_eq!(weights[i], [v * u, v * u * u, v * u * u * u]);
            }
        }
        Ok(())
    }

    #[test]
    fn real_permutation_panel_binds_rows_salts_and_outer_path() -> Result<()> {
        let mut rng = ChaCha20Rng::from_seed([135; 32]);
        let raw = (0..10)
            .map(|_| PolynomialCoeffs::new((0..N).map(|_| F::sample(&mut rng)).collect()))
            .collect::<Vec<_>>();
        let panel = Panel::commit(2, &raw)?;
        let root = panel.root();
        let mut block = Block::make(&panel)?;
        let r = std::array::from_fn::<_, BITS_ROW, _>(|_| E::sample(&mut rng));
        let c = std::array::from_fn::<_, 8, _>(|_| E::sample(&mut rng));
        let rows = dual(&r)?;
        let dense = equality(&r);
        let cols = equality(&c);
        let mut expected = E::ZERO;
        // Inputs and masks are consecutive groups of ten in this phase.
        for i in 0..20 {
            let mut value = E::ZERO;
            for (j, &weight) in dense.iter().enumerate() {
                let coeff = if i < 10 {
                    raw[i].coeffs[j]
                } else {
                    panel.polynomials[i / 3][4 * j + 1 + i % 3]
                };
                value += weight * E::from(coeff);
            }
            expected += value * cols[100 + i % 10 + 128 * (i / 10)];
        }
        assert_eq!(check_phase(2, root, &block, &rows, &cols)?, expected);
        assert!(check_phase(2, root, &block, &rows[1..], &cols).is_err());
        assert!(check_phase(2, root, &block, &rows, &cols[1..]).is_err());
        for phase in [0, 1, 3, 4] {
            assert!(block.authenticate(phase, root).is_err());
        }
        for i in [0, tree::GROUP - 1, tree::GROUP, D - 1] {
            let path = panel.open(i)?;
            assert_eq!(block.salts[i], path.row[WIDTHS[2]..]);
            assert_eq!(block.siblings, path.siblings[DEPTH..]);
        }
        block.salts[D - 1][SALT - 1] += F::ONE;
        assert!(block.authenticate(2, root).is_err());
        block.salts[D - 1][SALT - 1] -= F::ONE;
        block.columns[0][tree::GROUP] += F::ONE;
        assert!(block.authenticate(2, root).is_err());
        block.columns[0][tree::GROUP] -= F::ONE;
        block.siblings[OUTER - 1].elements[0] += F::ONE;
        assert!(block.authenticate(2, root).is_err());
        block.siblings[OUTER - 1].elements[0] -= F::ONE;
        block.authenticate(2, root)?;
        block.columns[0].pop();
        assert!(block.authenticate(2, root).is_err());
        Ok(())
    }
}
