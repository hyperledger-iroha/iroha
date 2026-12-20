//! In-memory opening experiment on committed wallet polynomials.
//!
//! The verifier uses public commitments and claims. Only timing and byte
//! counts leave this experiment. No hiding or recursive verifier is claimed.

#[path = "opening/product.rs"]
mod product;
#[path = "opening/public.rs"]
pub(crate) mod public;

use anyhow::{Result, ensure};
use plonky2::{
    field::{extension::Extendable, types::Field},
    hash::hash_types::RichField,
    iop::challenger::Challenger,
    plonk::config::Hasher,
};

const SHIFTED: usize = 2;
type Batching<F, H, E> = (Challenger<F, H>, Vec<E>);

// Columns 0,1 are Z, followed by partial products, wires and quotient chunks.
// Claims follow the same order at zeta, then Z_0 and Z_1 again at g*zeta.
// Implicit padding columns, claims and weights are all zero.
pub(crate) struct Instance<'a, F, E> {
    pub(crate) columns: Vec<&'a [F]>,
    pub(crate) claims: Vec<E>,
    pub(crate) points: [E; 2],
}

// Private intermediate state. Do not implement Debug or serialization.
struct Reduction<E> {
    rounds: Vec<[E; 2]>,
    terminal: E,
}

fn eq_weights<E: Field>(point: &[E]) -> Vec<E> {
    let mut row = Vec::with_capacity(1 << point.len());
    row.push(E::ONE);
    for &r in point {
        for i in 0..row.len() {
            let high = row[i] * r;
            row[i] -= high;
            row.push(high);
        }
    }
    row
}

// Sum products of two multilinears over adjacent pairs. Send the constant
// and quadratic terms. g(0)+g(1)=claim determines the linear term.
fn coefficients<E: Field>(a: &[E], b: &[E]) -> [E; 2] {
    debug_assert_eq!(a.len(), b.len());
    let mut terms = [E::ZERO; 2];
    for (x, y) in a.as_chunks::<2>().0.iter().zip(b.as_chunks::<2>().0) {
        terms[0] += x[0] * y[0];
        terms[1] += (x[1] - x[0]) * (y[1] - y[0]);
    }
    terms
}

fn bind<E: Field>(row: &mut Vec<E>, r: E) {
    for j in 0..row.len() / 2 {
        let a = row[2 * j];
        row[j] = a + r * (row[2 * j + 1] - a);
    }
    row.truncate(row.len() / 2);
}

fn round<F: RichField + Extendable<D>, H: Hasher<F>, const D: usize>(
    fs: &mut Challenger<F, H>,
    terms: &[F::Extension; 2],
) -> F::Extension {
    fs.observe_extension_elements::<D>(terms);
    fs.get_extension_challenge::<D>()
}

struct Claims<'a, E> {
    m: usize,
    n: usize,
    values: &'a [E],
    points: [E; 2],
}

impl<F, E: Copy> Instance<'_, F, E> {
    fn statement(&self) -> Result<Claims<'_, E>> {
        let Some(first) = self.columns.first() else {
            anyhow::bail!("empty coefficient table")
        };
        ensure!(
            self.columns
                .iter()
                .all(|column| column.len() == first.len())
        );
        Ok(Claims {
            n: first.len(),
            m: self.columns.len(),
            values: &self.claims,
            points: self.points,
        })
    }
}

// Absorb both evaluation points and every claim after binding the caps.
fn start<F: RichField + Extendable<D>, H: Hasher<F>, const D: usize>(
    original: &Challenger<F, H>,
    instance: &Claims<'_, F::Extension>,
) -> Result<Batching<F, H, F::Extension>> {
    let (m, n) = (instance.m, instance.n);
    ensure!((SHIFTED..=128).contains(&m) && instance.values.len() == m + SHIFTED);
    ensure!(n.is_power_of_two() && n <= 32768);
    let mut fs = original.clone();
    for byte in b"COEFF-SUMCHECK-PRODUCT-1" {
        fs.observe_element(F::from_canonical_u8(*byte));
    }
    fs.observe_element(F::from_canonical_usize(m));
    fs.observe_element(F::from_canonical_usize(n));
    fs.observe_extension_elements::<D>(&instance.points);
    fs.observe_extension_elements::<D>(instance.values);
    let weights = fs.get_n_extension_challenges::<D>(instance.values.len());
    Ok((fs, weights))
}

fn reduce<F: RichField + Extendable<D>, H: Hasher<F>, const D: usize>(
    original: &Challenger<F, H>,
    instance: &Instance<'_, F, F::Extension>,
) -> Result<Reduction<F::Extension>> {
    let (mut fs, weights) = start::<F, H, D>(original, &instance.statement()?)?;
    let m = instance.columns.len();
    let n = instance.columns[0].len();
    let width = m.next_power_of_two();
    let mut a = weights[..m].to_vec();
    let mut b = weights[m..].to_vec();
    a.resize(width, F::Extension::ZERO);
    b.resize(width, F::Extension::ZERO);

    // During the column rounds, summing over coefficient indices commutes
    // with binding a column bit. Precompute those two projections once.
    // Include even columns with zero shifted weight here, since the column
    // challenges mix them with the two Z columns.
    let mut projections = instance.points.map(|x| {
        let mut values = vec![F::Extension::ZERO; width];
        for (out, column) in values.iter_mut().zip(&instance.columns) {
            *out = column.iter().rev().fold(F::Extension::ZERO, |acc, &c| {
                acc * x + F::Extension::from(c)
            });
        }
        values
    });
    let mut challenges = Vec::new();
    let mut rounds = Vec::new();
    while a.len() > 1 {
        let low = coefficients(&a, &projections[0]);
        let high = coefficients(&b, &projections[1]);
        let terms = [low[0] + high[0], low[1] + high[1]];
        let r = round::<F, H, D>(&mut fs, &terms);
        rounds.push(terms);
        challenges.push(r);
        for row in &mut projections {
            bind(row, r);
        }
        bind(&mut a, r);
        bind(&mut b, r);
    }

    // One polynomial and one public weight vector of length n suffice.
    let mut table = vec![F::Extension::ZERO; n];
    for (column, w) in instance.columns.iter().zip(eq_weights(&challenges)) {
        for (v, &c) in table.iter_mut().zip(*column) {
            *v += F::Extension::from(c) * w;
        }
    }
    let [z, shifted] = instance.points;
    let mut public: Vec<_> = z
        .powers()
        .zip(shifted.powers())
        .take(n)
        .map(|(p, q)| a[0] * p + b[0] * q)
        .collect();
    while table.len() > 1 {
        let terms = coefficients(&table, &public);
        let r = round::<F, H, D>(&mut fs, &terms);
        rounds.push(terms);
        bind(&mut table, r);
        bind(&mut public, r);
    }
    Ok(Reduction {
        rounds,
        terminal: table[0],
    })
}

fn power_weight<E: Field>(mut base: E, point: &[E]) -> E {
    let mut result = E::ONE;
    for &r in point {
        result *= E::ONE + r * (base - E::ONE);
        base = base.square();
    }
    result
}

fn replay<F: RichField + Extendable<D>, H: Hasher<F>, const D: usize>(
    original: &Challenger<F, H>,
    instance: &Claims<'_, F::Extension>,
    proof: &Reduction<F::Extension>,
) -> Result<Batching<F, H, F::Extension>> {
    let (mut fs, weights) = start::<F, H, D>(original, instance)?;
    let m = instance.m;
    let high = m.next_power_of_two().ilog2() as usize;
    let low = instance.n.ilog2() as usize;
    ensure!(proof.rounds.len() == high + low, "wrong sumcheck dimension");
    let mut claim: F::Extension = instance
        .values
        .iter()
        .zip(&weights)
        .map(|(&y, &w)| y * w)
        .sum();
    let mut point = Vec::with_capacity(high + low);
    for terms in &proof.rounds {
        let r = round::<F, H, D>(&mut fs, terms);
        let [c, q] = *terms;
        claim = c + r * (claim - c - c + (r - F::Extension::ONE) * q);
        point.push(r);
    }
    let (cols, rows) = point.split_at(high);
    let col = eq_weights(cols);
    let mut public = F::Extension::ZERO;
    for (&base, group) in instance.points.iter().zip(weights.chunks(m)) {
        let w: F::Extension = group.iter().zip(&col).map(|(&x, &y)| x * y).sum();
        public += w * power_weight(base, rows);
    }
    ensure!(
        claim == proof.terminal * public,
        "invalid sumcheck reduction"
    );

    fs.observe_extension_element::<D>(&proof.terminal);
    Ok((fs, point))
}

// A separate reference for the algebra tests. This is the only checker
// that reads the witness. The public verifier has no table argument.
#[cfg(test)]
fn check<F: RichField + Extendable<D>, H: Hasher<F>, const D: usize>(
    original: &Challenger<F, H>,
    instance: &Instance<'_, F, F::Extension>,
    proof: &Reduction<F::Extension>,
) -> Result<()> {
    let statement = instance.statement()?;
    let (_, point) = replay::<F, H, D>(original, &statement, proof)?;
    let (cols, rows) = point.split_at(statement.m.next_power_of_two().ilog2() as usize);
    let col = eq_weights(cols);
    let row = eq_weights(rows);
    let mut expected = F::Extension::ZERO;
    for (column, w) in instance.columns.iter().zip(col) {
        let dot: F::Extension = column
            .iter()
            .zip(&row)
            .map(|(&c, &weight)| F::Extension::from(c) * weight)
            .sum();
        expected += dot * w;
    }
    ensure!(
        expected == proof.terminal,
        "private table disagrees with terminal"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::{
        field::{
            extension::quadratic::QuadraticExtension as Quad,
            goldilocks_field::GoldilocksField as F,
        },
        hash::poseidon2::Poseidon2Hash as H,
    };
    type E = Quad<F>;

    fn example(columns: &[Vec<F>]) -> Instance<'_, F, E> {
        let z = Quad([F::from_canonical_u32(17), F::from_canonical_u32(3)]);
        let shifted = z * E::primitive_root_of_unity(columns[0].len().ilog2() as usize);
        let eval = |x: E, c: &Vec<F>| {
            x.powers()
                .zip(c)
                .map(|(power, &v)| power * E::from(v))
                .sum::<E>()
        };
        let claims = columns
            .iter()
            .map(|c| eval(z, c))
            .chain(columns[..2].iter().map(|c| eval(shifted, c)))
            .collect();
        Instance {
            columns: columns.iter().map(Vec::as_slice).collect(),
            claims,
            points: [z, shifted],
        }
    }

    #[test]
    fn each_round_binds_the_transcript_claims_and_terminal_oracle() -> Result<()> {
        let table: Vec<Vec<_>> = (1..=5)
            .map(|j| {
                (0..32)
                    .map(|i| F::from_canonical_usize(13 * i + j * j + 17 * i * j))
                    .collect()
            })
            .collect();
        let mut instance = example(&table);
        let mut fs = Challenger::<F, H>::new();
        fs.observe_element(F::ONE);
        let mut baseline = fs.clone();
        let mut proof = reduce::<F, H, 2>(&fs, &instance)?;
        check::<F, H, 2>(&fs, &instance, &proof)?;
        assert_eq!(proof.rounds.len(), 8);
        assert!(check::<F, H, 2>(&Challenger::new(), &instance, &proof).is_err());
        for i in 0..instance.claims.len() {
            instance.claims[i] += E::ONE;
            let rederived = reduce::<F, H, 2>(&fs, &instance)?;
            assert!(check::<F, H, 2>(&fs, &instance, &rederived).is_err());
            instance.claims[i] -= E::ONE;
        }
        for i in 0..proof.rounds.len() {
            for k in 0..2 {
                proof.rounds[i][k] += E::ONE;
                assert!(check::<F, H, 2>(&fs, &instance, &proof).is_err());
                proof.rounds[i][k] -= E::ONE;
            }
        }
        let mut changed = table[4].clone();
        changed[31] += F::ONE;
        instance.columns[4] = &changed;
        let error = check::<F, H, 2>(&fs, &instance, &proof).unwrap_err();
        assert_eq!(error.to_string(), "private table disagrees with terminal");
        instance.columns[4] = &table[4];
        proof.rounds.pop();
        assert!(check::<F, H, 2>(&fs, &instance, &proof).is_err());
        assert_eq!(fs.get_n_challenges(32), baseline.get_n_challenges(32));
        Ok(())
    }

    #[test]
    fn zero_padded_table_and_dimensions_are_unambiguous() -> Result<()> {
        let fs = Challenger::<F, H>::new();
        let table = vec![vec![F::ZERO; 8]; 79];
        let mut instance = example(&table);
        let proof = reduce::<F, H, 2>(&fs, &instance)?;
        assert_eq!(proof.rounds.len(), 10);
        assert_eq!(proof.terminal, E::ZERO);
        check::<F, H, 2>(&fs, &instance, &proof)?;
        instance.columns[1] = &table[1][..4];
        assert!(check::<F, H, 2>(&fs, &instance, &proof).is_err());
        instance.columns.fill(&table[1][..5]);
        assert!(reduce::<F, H, 2>(&fs, &instance).is_err());
        instance.columns.fill(&table[0]);
        instance.claims.pop();
        assert!(reduce::<F, H, 2>(&fs, &instance).is_err());
        instance.columns.clear();
        assert!(reduce::<F, H, 2>(&fs, &instance).is_err());
        Ok(())
    }
}
