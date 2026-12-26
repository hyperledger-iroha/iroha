//! In-memory public terminal opening. Never export this additional transcript.
//! TODO: review hiding, composition and recursion before any wire use.

use super::{Claims, Instance, Reduction, eq_weights, product, reduce, replay};
use anyhow::{Result, ensure};
use plonky2::{
    field::{
        extension::{Extendable, FieldExtension},
        ops::Square,
        polynomial::PolynomialCoeffs,
        types::Field,
    },
    fri::{
        FriChallenger, FriParams, FriParamsObserve,
        oracle::PolynomialBatch,
        proof::FriProof,
        structure::{
            FriBatchInfo, FriCoefficient, FriInstanceInfo, FriOpeningBatch, FriOpeningExpression,
            FriOpeningTerm, FriOpenings, FriOracleInfo, FriPolynomialInfo,
        },
        verifier::verify_fri_proof,
    },
    hash::{hash_types::RichField, merkle_tree::MerkleCap},
    iop::challenger::Challenger,
    plonk::config::{GenericConfig, Hasher},
    util::timing::TimingTree,
};
use std::time::Instant;

// Public inputs come from the checked PLONK statement. Never take an
// oracle layout, degree bound, evaluation point or initial cap from Proof.
struct Statement<'a, F: RichField + Extendable<D>, H: Hasher<F>, const D: usize> {
    claims: Claims<'a, F::Extension>,
    widths: [usize; 3],
    caps: [MerkleCap<F, H>; 3],
    params: &'a FriParams,
}

struct Proof<F: RichField + Extendable<D>, H: Hasher<F>, const D: usize> {
    sum: Reduction<F::Extension>,
    adjacent: F::Extension,
    auxiliary: MerkleCap<F, H>,
    values: [F::Extension; 3],
    fri: FriProof<F, H, D>,
}

struct Challenge<F: RichField + Extendable<D>, H: Hasher<F>, const D: usize> {
    fs: Challenger<F, H>,
    x: F::Extension,
    col: Vec<F::Extension>,
    rows: Vec<F::Extension>,
}

impl<F: RichField + Extendable<D>, H: Hasher<F>, const D: usize> Statement<'_, F, H, D> {
    fn transcript(&self) -> Result<Challenger<F, H>> {
        let cfg = &self.params.config;
        ensure!(D == 2 && H::HASH_SIZE == 32 && self.params.leaf_hiding);
        ensure!(
            self.widths.iter().all(|w| (1..=128).contains(w))
                && self.claims.m == self.widths.iter().sum::<usize>()
        );
        ensure!(
            (1..=15).contains(&self.params.degree_bits)
                && self.claims.n == 1 << self.params.degree_bits
        );
        ensure!(self.widths[0] >= 2 && self.claims.m <= 128);
        ensure!(
            cfg.cap_height <= 1
                && (1..=22).contains(&cfg.num_query_rounds)
                && (1..=6).contains(&cfg.rate_bits)
                && cfg.proof_of_work_bits <= 1
        );
        let arities = &self.params.reduction_arity_bits;
        ensure!(
            (1..=15).contains(&arities.len())
                && arities.iter().all(|a| (1..=4).contains(a))
                && arities.iter().sum::<usize>() <= self.params.degree_bits
        );
        let mut fs = Challenger::<F, H>::new();
        for byte in b"OPEN-TERMINAL-PRODUCT-1" {
            fs.observe_element(F::from_canonical_u8(*byte));
        }
        self.params.observe(&mut fs);
        for (n, cap) in self.widths.iter().zip(&self.caps) {
            ensure!(cap.0.len() == 1 << cfg.cap_height);
            fs.observe_element(F::from_canonical_usize(*n));
            fs.observe_cap(cap);
        }
        Ok(fs)
    }

    fn challenge(
        &self,
        sum: &Reduction<F::Extension>,
        adjacent: F::Extension,
        auxiliary: &MerkleCap<F, H>,
    ) -> Result<Challenge<F, H, D>> {
        let initial = self.transcript()?;
        ensure!(auxiliary.0.len() == 1 << self.params.config.cap_height);
        let (mut fs, point) = replay::<F, H, D>(&initial, &self.claims, sum)?;
        let (col, rows) = point.split_at(point.len() - self.params.degree_bits);
        fs.observe_extension_element::<D>(&adjacent);
        fs.observe_cap(auxiliary);
        let x = fs.get_extension_challenge::<D>();
        // The LDE coset is entirely inside the base field.
        ensure!(!x.is_in_basefield(), "degenerate opening point");
        Ok(Challenge {
            fs,
            x,
            col: eq_weights(col),
            rows: rows.to_vec(),
        })
    }

    // The original 79 columns enter ONE logical polynomial. Each of
    // the other two expressions recombines two extension components.
    fn fri_instance(&self, challenge: &Challenge<F, H, D>) -> FriInstanceInfo<F, D> {
        let term = |oracle_index, polynomial_index, c| FriOpeningTerm {
            polynomial: FriPolynomialInfo {
                oracle_index,
                polynomial_index,
            },
            coefficient: FriCoefficient::Constant(c),
        };
        let mut weights = challenge.col.iter();
        let mut terms = Vec::with_capacity(self.claims.m);
        for (i, n) in self.widths.iter().enumerate() {
            for j in 0..*n {
                terms.push(term(i, j, *weights.next().expect("padded column weights")));
            }
        }
        let mut openings = vec![FriOpeningExpression { terms }];
        for offset in [0, D] {
            let terms = (0..D)
                .map(|i| {
                    let mut basis = [F::ZERO; D];
                    basis[i] = F::ONE;
                    term(3, offset + i, F::Extension::from_basefield_array(basis))
                })
                .collect();
            openings.push(FriOpeningExpression { terms });
        }
        let oracles = self
            .widths
            .into_iter()
            .chain([D * 2])
            .map(|num_polys| FriOracleInfo {
                num_polys,
                blinding: true,
            })
            .collect();
        FriInstanceInfo {
            oracles,
            batches: vec![FriBatchInfo {
                point: challenge.x,
                openings,
            }],
        }
    }

    // No polynomial batches, coefficients, cached weights or prover
    // challenger cross this boundary. Re-derive every challenge.
    fn verify<C: GenericConfig<D, F = F, Hasher = H>>(
        &self,
        proof: &Proof<F, H, D>,
    ) -> Result<Vec<usize>> {
        let p = self.params;
        let mut challenge = self.challenge(&proof.sum, proof.adjacent, &proof.auxiliary)?;
        let [value, low, high] = proof.values;
        product::verify(
            challenge.x,
            value,
            &challenge.rows,
            proof.sum.terminal,
            [low, high, proof.adjacent],
        )?;
        let instance = self.fri_instance(&challenge);
        let openings = FriOpenings {
            batches: vec![FriOpeningBatch {
                values: proof.values.to_vec(),
            }],
        };
        let fri = &proof.fri;
        ensure!(fri.commit_phase_merkle_caps.len() == p.reduction_arity_bits.len());
        ensure!(
            fri.commit_phase_merkle_caps
                .iter()
                .all(|cap| cap.0.len() == 1 << p.config.cap_height)
        );
        ensure!(fri.query_round_proofs.len() == p.config.num_query_rounds);
        ensure!(fri.final_poly.len() == p.final_poly_len());
        challenge.fs.observe_openings(&openings);
        let draws = challenge.fs.fri_challenges::<C, D>(
            &fri.commit_phase_merkle_caps,
            &fri.final_poly,
            fri.pow_witness,
            p.degree_bits,
            &p.config,
            None,
            None,
        );
        ensure!(
            draws.fri_query_indices.len() == p.config.num_query_rounds
                && draws.fri_betas.len() == p.reduction_arity_bits.len()
        );
        let mut caps = self.caps.to_vec();
        caps.push(proof.auxiliary.clone());
        verify_fri_proof::<F, C, D>(&instance, &openings, &draws, &caps, fri, p)?;
        Ok(draws.fri_query_indices)
    }
}

// The caller supplies a memory-bounded salted constructor on Android.
// Tests use the unmodified dense backend on small domains.
pub(crate) fn audit<F: RichField + Extendable<D>, C: GenericConfig<D, F = F>, const D: usize>(
    batches: [&PolynomialBatch<F, C, D>; 3],
    claims: Vec<F::Extension>,
    points: [F::Extension; 2],
    params: &FriParams,
    op: &str,
    commit: impl FnOnce(Vec<PolynomialCoeffs<F>>) -> PolynomialBatch<F, C, D>,
) -> Result<()> {
    let widths = batches.map(|b| b.polynomials.len());
    ensure!(batches.iter().all(|b| b.degree_log == params.degree_bits
        && b.blinding
        && b.rate_bits == params.config.rate_bits));
    let columns = batches
        .iter()
        .flat_map(|b| b.polynomials.iter().map(|p| p.coeffs.as_slice()))
        .collect();
    let private = Instance {
        columns,
        claims,
        points,
    };
    let statement = Statement::<F, C::Hasher, D> {
        claims: private.statement()?,
        widths,
        caps: batches.map(|b| b.merkle_tree.cap.clone()),
        params,
    };
    let timer = Instant::now();
    let fs = statement.transcript()?;
    let sum = reduce::<F, C::Hasher, D>(&fs, &private)?;
    let reduction_us = timer.elapsed().as_micros();
    let timer = Instant::now();
    let (_, point) = replay::<F, C::Hasher, D>(&fs, &statement.claims, &sum)?;
    let (col, rows) = point.split_at(point.len() - params.degree_bits);
    let mut poly = PolynomialCoeffs::zero(statement.claims.n);
    for (column, w) in private.columns.iter().zip(eq_weights(col)) {
        for (v, &c) in poly.coeffs.iter_mut().zip(*column) {
            *v += F::Extension::from(c) * w;
        }
    }
    let (low, high, adjacent) = product::split(&poly.coeffs, rows, sum.terminal)?;
    let mut parts = Vec::with_capacity(2 * D);
    for p in [&low, &high] {
        for j in 0..D {
            parts.push(PolynomialCoeffs::new(
                p.iter().map(|e| e.to_basefield_array()[j]).collect(),
            ));
        }
    }
    let product_us = timer.elapsed().as_micros();
    let timer = Instant::now();
    let aux = commit(parts);
    ensure!(
        aux.blinding
            && aux.degree_log == params.degree_bits
            && aux.rate_bits == params.config.rate_bits
            && aux.polynomials.len() == D * 2
    );
    let auxiliary = aux.merkle_tree.cap.clone();
    let mut challenge = statement.challenge(&sum, adjacent, &auxiliary)?;
    let instance = statement.fri_instance(&challenge);
    let values = [
        poly,
        PolynomialCoeffs::new(low),
        PolynomialCoeffs::new(high),
    ]
    .map(|p| p.eval(challenge.x));
    let openings = FriOpenings {
        batches: vec![FriOpeningBatch {
            values: values.to_vec(),
        }],
    };
    challenge.fs.observe_openings(&openings);
    let fri = PolynomialBatch::<F, C, D>::prove_openings(
        &instance,
        &[batches[0], batches[1], batches[2], &aux],
        &mut challenge.fs,
        params,
        None,
        None,
        &mut TimingTree::default(),
    );
    let mut proof = Proof {
        sum,
        adjacent,
        auxiliary,
        values,
        fri,
    };
    drop(aux);
    let opening_us = timer.elapsed().as_micros();
    let timer = Instant::now();
    let indices = statement.verify::<C>(&proof)?;
    let verify_us = timer.elapsed().as_micros();
    // Change each original tree and the new tree independently. Also
    // test consistent product values that are unbound to the commitments.
    let mut rejected = 0;
    macro_rules! reject {
        ($place:expr,$delta:expr) => {{
            $place += $delta;
            ensure!(
                statement.verify::<C>(&proof).is_err(),
                "alteration accepted"
            );
            $place -= $delta;
            rejected += 1;
        }};
    }
    reject!(proof.sum.rounds[0][1], F::Extension::ONE);
    reject!(proof.sum.terminal, F::Extension::ONE);
    reject!(proof.adjacent, F::Extension::ONE);
    for i in 0..3 {
        reject!(proof.values[i], F::Extension::ONE);
    }
    for i in 0..4 {
        reject!(
            proof.fri.query_round_proofs[0]
                .initial_trees_proof
                .evals_proofs[i]
                .0[0],
            F::ONE
        );
    }
    reject!(proof.fri.final_poly.coeffs[0], F::Extension::ONE);
    let saved = proof.values;
    proof.values[0] += F::Extension::ONE;
    // Solve the product equation for the forged low opening.
    let mut power = challenge.x;
    let mut r = F::Extension::ONE;
    for &bit in rows {
        r *= bit + (F::Extension::ONE - bit) * power;
        power = power.square();
    }
    proof.values[1] += challenge.x.square() * r;
    product::verify(
        challenge.x,
        proof.values[0],
        rows,
        proof.sum.terminal,
        [proof.values[1], proof.values[2], proof.adjacent],
    )?;
    ensure!(
        statement.verify::<C>(&proof).is_err(),
        "unbound but consistent openings accepted"
    );
    rejected += 1;
    proof.values = saved;
    let cap = proof
        .fri
        .commit_phase_merkle_caps
        .pop()
        .ok_or_else(|| anyhow::anyhow!("empty FRI proof"))?;
    ensure!(
        statement.verify::<C>(&proof).is_err(),
        "missing cap accepted"
    );
    rejected += 1;
    proof.fri.commit_phase_merkle_caps.push(cap);
    ensure!(statement.verify::<C>(&proof)? == indices);

    // Count field words and hashes from the actual compressed proof. This
    // measurement does not include a wire header or the PLONK claims.
    let rounds = proof.sum.rounds.len();
    let field_bytes = (2 * rounds + 1) * D * 8;
    let auxiliary_bytes = proof.auxiliary.0.len() * C::Hasher::HASH_SIZE + 4 * D * 8;
    let compressed = proof.fri.compress(&indices, params);
    let queries = &compressed.query_round_proofs;
    let mut row_bytes = 0;
    let mut path_bytes = 0;
    for leaf in queries.initial_trees_proofs.values() {
        for (row, path) in &leaf.evals_proofs {
            row_bytes += row.len() * 8;
            path_bytes += path.siblings.len() * C::Hasher::HASH_SIZE;
        }
    }
    let mut fri_bytes = compressed.final_poly.len() * D * 8 + 8;
    for cap in &compressed.commit_phase_merkle_caps {
        fri_bytes += cap.0.len() * C::Hasher::HASH_SIZE;
    }
    for step in queries.steps.iter().flat_map(|level| level.values()) {
        fri_bytes +=
            step.evals.len() * D * 8 + step.merkle_proof.siblings.len() * C::Hasher::HASH_SIZE;
    }
    let unique = queries.initial_trees_proofs.len();
    ensure!(row_bytes == unique * (statement.claims.m + 2 * D + 4 * 4) * 8);
    let terminal_bytes = auxiliary_bytes + row_bytes + path_bytes + fri_bytes;
    eprintln!(
        "checked_opening op={op} columns={} rows={} claims={} rounds={rounds} field_bytes={field_bytes} unique={unique} auxiliary_bytes={auxiliary_bytes} row_bytes={row_bytes} path_bytes={path_bytes} fri_bytes={fri_bytes} terminal_bytes={terminal_bytes} reduction_us={reduction_us} product_us={product_us} opening_us={opening_us} verify_us={verify_us} mutations_rejected={rejected}",
        statement.claims.m,
        statement.claims.n,
        statement.claims.values.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::fri::{FriConfig, FriReductionStrategy};
    use plonky2::plonk::config::PoseidonGoldilocksConfig as C;
    type F = <C as GenericConfig<2>>::F;
    type E = <F as Extendable<2>>::Extension;

    #[test]
    fn public_verification_binds_each_committed_oracle() -> Result<()> {
        let params = FriParams {
            degree_bits: 5,
            leaf_hiding: true,
            reduction_arity_bits: vec![2, 1],
            config: FriConfig {
                rate_bits: 2,
                cap_height: 1,
                proof_of_work_bits: 1,
                num_query_rounds: 5,
                reduction_strategy: FriReductionStrategy::Fixed(vec![2, 1]),
            },
        };
        let commit = |columns| {
            PolynomialBatch::<F, C, 2>::from_coeffs(
                columns,
                2,
                true,
                1,
                &mut TimingTree::default(),
                None,
            )
        };
        let batches = [2, 1, 3].map(|n| {
            commit(
                (0..n)
                    .map(|j| {
                        PolynomialCoeffs::new(
                            (0..32)
                                .map(|i| F::from_canonical_usize((n + j + 1) * (1 + i * i)))
                                .collect(),
                        )
                    })
                    .collect(),
            )
        });
        let z = E::from_basefield_array([F::ONE, F::TWO]);
        let points = [z, z * E::primitive_root_of_unity(5)];
        let claims: Vec<_> = batches
            .iter()
            .flat_map(|b| &b.polynomials)
            .map(|p| p.to_extension::<2>().eval(points[0]))
            .chain(
                batches[0]
                    .polynomials
                    .iter()
                    .map(|p| p.to_extension::<2>().eval(points[1])),
            )
            .collect();
        let refs = batches.each_ref();
        audit::<F, C, 2>(refs, claims.clone(), points, &params, "unit", commit)?;
        // Replace a commitment without changing the coefficient vectors.
        let mut wrong = commit(batches[1].polynomials.clone());
        wrong.merkle_tree.cap = batches[2].merkle_tree.cap.clone();
        ensure!(
            audit::<F, C, 2>(
                [refs[0], &wrong, refs[2]],
                claims,
                points,
                &params,
                "unit",
                commit
            )
            .is_err()
        );
        Ok(())
    }
}
