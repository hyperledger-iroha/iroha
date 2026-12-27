//! IPA smoke circuits sharing the P128Pow5T3 chip.
//!
//! Each public value occupies row zero of a separate instance column, matching
//! the Pasta envelope. Hash inputs and outputs are connected by cell copies.
//! All offsets are absolute within a single Axiom region.

use halo2_proofs::{
    circuit::{Layouter, Region, SimpleFloorPlanner, Value},
    halo2curves::pasta::Fp,
    plonk::{Advice, Circuit, Column, ConstraintSystem, Error, Expression, Instance, Selector},
    poly::Rotation,
};

use super::{
    pasta_tiny::{VoteBoolCommitMerkle8, vote_bool_commit_merkle8_sample_inputs},
    poseidon_depth::{AnonTransfer2x2CommitMerklePoseidon, VoteBoolCommitMerklePoseidon},
    pow5::{self, Word},
};

/// Public opening of the sample two-word commitment.
#[derive(Clone, Default)]
pub struct CommitOpenPoseidon;

/// Eight-level membership fixture with both branch directions.
#[derive(Clone, Default)]
pub struct Merkle2Poseidon;

/// Shared constraint columns for the Pasta proof fixtures.
#[derive(Clone, Debug)]
pub struct Config<const N: usize> {
    permutation: pow5::Config,
    input: [Column<Advice>; 5],
    public: [Column<Instance>; N],
    path: Selector,
    bit: Selector,
    balance: Selector,
    tag: Selector,
}

impl<const N: usize> Config<N> {
    fn configure(meta: &mut ConstraintSystem<Fp>) -> Self {
        let permutation = pow5::Config::configure(meta);
        let input = std::array::from_fn(|_| {
            let column = meta.advice_column();
            meta.enable_equality(column);
            column
        });
        let public = std::array::from_fn(|_| {
            let column = meta.instance_column();
            meta.enable_equality(column);
            column
        });
        let path = meta.selector();
        let bit = meta.selector();
        let balance = meta.selector();
        let tag = meta.selector();
        meta.create_gate("vote bit", |meta| {
            let v = meta.query_advice(input[0], Rotation::cur());
            [meta.query_selector(bit) * v.clone() * (v - Expression::Constant(Fp::one()))]
        });
        meta.create_gate("branch direction and ordered children", |meta| {
            let q = meta.query_selector(path);
            let [node, sibling, dir, left, right] =
                input.map(|col| meta.query_advice(col, Rotation::cur()));
            let delta = dir.clone() * (sibling.clone() - node.clone());
            [
                q.clone() * dir.clone() * (dir - Expression::Constant(Fp::one())),
                q.clone() * (left - node - delta.clone()),
                q * (right - sibling + delta),
            ]
        });
        meta.create_gate("transfer balance", |meta| {
            let [a, b, c, d] =
                std::array::from_fn(|i| meta.query_advice(input[i], Rotation::cur()));
            [meta.query_selector(balance) * (a + b - c - d)]
        });
        meta.create_gate("transfer commitment and nullifier offset", |meta| {
            let digest = meta.query_advice(input[0], Rotation::cur());
            let tagged = meta.query_advice(input[1], Rotation::cur());
            [meta.query_selector(tag) * (tagged - digest - Expression::Constant(Fp::from(7)))]
        });
        Self {
            permutation,
            input,
            public,
            path,
            bit,
            balance,
            tag,
        }
    }

    fn word(
        &self,
        region: &mut Region<'_, Fp>,
        row: usize,
        index: usize,
        value: Value<Fp>,
    ) -> Word {
        (
            region.assign_advice(self.input[index], row, value).cell(),
            value,
        )
    }

    fn copy(&self, region: &mut Region<'_, Fp>, row: usize, index: usize, word: Word) {
        let copied = self.word(region, row, index, word.1);
        region.constrain_equal(copied.0, word.0);
    }

    fn parent(
        &self,
        region: &mut Region<'_, Fp>,
        offset: &mut usize,
        node: Word,
        sibling: Word,
        direction: Fp,
    ) -> Result<Word, Error> {
        self.path.enable(region, *offset)?;
        self.copy(region, *offset, 0, node);
        self.copy(region, *offset, 1, sibling);
        self.word(region, *offset, 2, Value::known(direction));
        let delta = (sibling.1 - node.1).map(|diff| direction * diff);
        let left = self.word(region, *offset, 3, node.1 + delta);
        let right = self.word(region, *offset, 4, sibling.1 - delta);
        self.permutation.hash(region, offset, [left, right])
    }

    fn path<const DEPTH: usize>(
        &self,
        region: &mut Region<'_, Fp>,
        offset: &mut usize,
        mut node: Word,
        siblings: [Fp; DEPTH],
        directions: [Fp; DEPTH],
    ) -> Result<Word, Error> {
        for (sibling, direction) in siblings.into_iter().zip(directions) {
            let sibling = self.word(region, *offset, 1, Value::known(sibling));
            *offset += 1;
            node = self.parent(region, offset, node, sibling, direction)?;
        }
        Ok(node)
    }

    fn expose(&self, layouter: &mut impl Layouter<Fp>, words: [Word; N]) {
        for (word, column) in words.into_iter().zip(self.public) {
            layouter.constrain_instance(word.0, column, 0);
        }
    }
}

impl Config<2> {
    fn vote<const DEPTH: usize>(
        &self,
        mut layouter: impl Layouter<Fp>,
        (v, rho, siblings, directions): (Fp, Fp, [Fp; DEPTH], [Fp; DEPTH]),
    ) -> Result<(), Error> {
        let public = layouter.assign_region(
            || "vote and membership",
            |mut region| {
                let mut offset = 0;
                self.bit.enable(&mut region, offset)?;
                let opening = [
                    self.word(&mut region, offset, 0, Value::known(v)),
                    self.word(&mut region, offset, 1, Value::known(rho)),
                ];
                let commitment = self.permutation.hash(&mut region, &mut offset, opening)?;
                let root = self.path(&mut region, &mut offset, commitment, siblings, directions)?;
                Ok([commitment, root])
            },
        )?;
        self.expose(&mut layouter, public);
        Ok(())
    }
}

impl Config<6> {
    fn tagged_pair(
        &self,
        region: &mut Region<'_, Fp>,
        offset: &mut usize,
        pair: [Word; 2],
    ) -> Result<Word, Error> {
        let digest = self.permutation.hash(region, offset, pair)?;
        self.tag.enable(region, *offset)?;
        self.copy(region, *offset, 0, digest);
        let tagged = self.word(region, *offset, 1, digest.1.map(|v| v + Fp::from(7)));
        *offset += 1;
        Ok(tagged)
    }
}

impl Circuit<Fp> for CommitOpenPoseidon {
    type Config = Config<1>;
    type FloorPlanner = SimpleFloorPlanner;
    type Params = ();

    fn without_witnesses(&self) -> Self {
        Self
    }

    fn configure(meta: &mut ConstraintSystem<Fp>) -> Self::Config {
        Config::configure(meta)
    }

    fn synthesize(&self, cfg: Self::Config, mut layouter: impl Layouter<Fp>) -> Result<(), Error> {
        let commitment = layouter.assign_region(
            || "commitment opening",
            |mut region| {
                let left = cfg.word(&mut region, 0, 0, Value::known(Fp::from(11)));
                let right = cfg.word(&mut region, 0, 1, Value::known(Fp::from(31)));
                cfg.permutation.hash(&mut region, &mut 0, [left, right])
            },
        )?;
        cfg.expose(&mut layouter, [commitment]);
        Ok(())
    }
}

fn sample_path() -> (Fp, [Fp; 8], [Fp; 8]) {
    (
        Fp::from(9),
        [5, 11, 7, 13, 17, 23, 19, 29].map(Fp::from),
        [0, 1, 1, 0, 1, 0, 1, 0].map(Fp::from),
    )
}

#[cfg(test)]
pub(crate) fn merkle2_poseidon_sample_root() -> Fp {
    let (mut node, siblings, dirs) = sample_path();
    for (sibling, direction) in siblings.into_iter().zip(dirs) {
        node = if direction == Fp::one() {
            pow5::hash(sibling, node)
        } else {
            pow5::hash(node, sibling)
        };
    }
    node
}

impl Circuit<Fp> for Merkle2Poseidon {
    type Config = Config<1>;
    type FloorPlanner = SimpleFloorPlanner;
    type Params = ();

    fn without_witnesses(&self) -> Self {
        Self
    }

    fn configure(meta: &mut ConstraintSystem<Fp>) -> Self::Config {
        Config::configure(meta)
    }

    fn synthesize(&self, cfg: Self::Config, mut layouter: impl Layouter<Fp>) -> Result<(), Error> {
        let root = layouter.assign_region(
            || "membership",
            |mut region| {
                let (leaf, siblings, dirs) = sample_path();
                let leaf = cfg.word(&mut region, 0, 0, Value::known(leaf));
                cfg.path(&mut region, &mut 1, leaf, siblings, dirs)
            },
        )?;
        cfg.expose(&mut layouter, [root]);
        Ok(())
    }
}

impl Circuit<Fp> for VoteBoolCommitMerkle8 {
    type Config = Config<2>;
    type FloorPlanner = SimpleFloorPlanner;
    type Params = ();

    fn without_witnesses(&self) -> Self {
        Self
    }

    fn configure(meta: &mut ConstraintSystem<Fp>) -> Self::Config {
        Config::configure(meta)
    }

    fn synthesize(&self, cfg: Self::Config, layouter: impl Layouter<Fp>) -> Result<(), Error> {
        cfg.vote(layouter, vote_bool_commit_merkle8_sample_inputs())
    }
}

impl<const DEPTH: usize> Circuit<Fp> for VoteBoolCommitMerklePoseidon<DEPTH> {
    type Config = Config<2>;
    type FloorPlanner = SimpleFloorPlanner;
    type Params = ();

    fn without_witnesses(&self) -> Self {
        Self
    }

    fn configure(meta: &mut ConstraintSystem<Fp>) -> Self::Config {
        Config::configure(meta)
    }

    fn synthesize(&self, cfg: Self::Config, layouter: impl Layouter<Fp>) -> Result<(), Error> {
        cfg.vote::<DEPTH>(
            layouter,
            (
                Fp::one(),
                Fp::from(12_345),
                std::array::from_fn(|i| Fp::from(20 + i as u64)),
                std::array::from_fn(|i| Fp::from((i % 2) as u64)),
            ),
        )
    }
}

impl<const DEPTH: usize> Circuit<Fp> for AnonTransfer2x2CommitMerklePoseidon<DEPTH> {
    type Config = Config<6>;
    type FloorPlanner = SimpleFloorPlanner;
    type Params = ();

    fn without_witnesses(&self) -> Self {
        Self
    }

    fn configure(meta: &mut ConstraintSystem<Fp>) -> Self::Config {
        Config::configure(meta)
    }

    fn synthesize(&self, cfg: Self::Config, mut layouter: impl Layouter<Fp>) -> Result<(), Error> {
        let public = layouter.assign_region(
            || "balanced transfer and dual membership",
            |mut region| {
                cfg.balance.enable(&mut region, 0)?;
                let amounts = [7, 5, 6, 6];
                let inputs: [_; 4] = std::array::from_fn(|i| {
                    cfg.word(&mut region, 0, i, Value::known(Fp::from(amounts[i])))
                });
                let mut offset = 1;
                let mut opening = |amount: Word, randomness| {
                    let r = cfg.word(&mut region, offset, 1, Value::known(Fp::from(randomness)));
                    cfg.tagged_pair(&mut region, &mut offset, [amount, r])
                };
                let cm0 = opening(inputs[0], 11)?;
                let cm1 = opening(inputs[1], 13)?;
                let cm2 = opening(inputs[2], 17)?;
                let cm3 = opening(inputs[3], 19)?;
                let sk = cfg.word(&mut region, offset, 0, Value::known(Fp::from(1_234_567)));
                let serial = cfg.word(&mut region, offset, 1, Value::known(Fp::from(42)));
                let nf = cfg.tagged_pair(&mut region, &mut offset, [sk, serial])?;
                // Adjacent leaves have opposite first directions and a common upper path.
                let (mut a, mut b) = (cm0, cm1);
                for depth in 0..DEPTH {
                    let (sibling_a, sibling_b, dir_b) = if depth == 0 {
                        (cm1, cm0, Fp::one())
                    } else {
                        let sibling = cfg.word(
                            &mut region,
                            offset,
                            1,
                            Value::known(Fp::from(20 + depth as u64)),
                        );
                        offset += 1;
                        (sibling, sibling, Fp::zero())
                    };
                    a = cfg.parent(&mut region, &mut offset, a, sibling_a, Fp::zero())?;
                    b = cfg.parent(&mut region, &mut offset, b, sibling_b, dir_b)?;
                }
                region.constrain_equal(a.0, b.0);
                Ok([cm0, cm1, cm2, cm3, nf, a])
            },
        )?;
        cfg.expose(&mut layouter, public);
        Ok(())
    }
}

// Expected public inputs from the independent native implementation.
#[cfg(test)]
pub(crate) mod samples {
    use halo2_proofs::halo2curves::pasta::Fp;

    use super::super::pow5::hash;

    pub(crate) fn commitment() -> Fp {
        hash(Fp::from(11), Fp::from(31))
    }

    pub(crate) fn vote(depth: u64) -> [Fp; 2] {
        let commit = hash(Fp::from(1), Fp::from(12_345));
        let mut root = commit;
        for i in 0..depth {
            let sibling = Fp::from(20 + i);
            root = if i % 2 == 0 {
                hash(root, sibling)
            } else {
                hash(sibling, root)
            };
        }
        [commit, root]
    }

    pub(crate) fn transfer(depth: u64) -> [Fp; 6] {
        let tagged = |a: u64, b: u64| hash(Fp::from(a), Fp::from(b)) + Fp::from(7);
        let cm_in0 = tagged(7, 11);
        let cm_in1 = tagged(5, 13);
        let cm_out0 = tagged(6, 17);
        let cm_out1 = tagged(6, 19);
        let nf = tagged(1_234_567, 42);
        // The two input commitments are siblings at the first level.
        let mut root = hash(cm_in0, cm_in1);
        for i in 1..depth {
            root = hash(root, Fp::from(20 + i));
        }
        [cm_in0, cm_in1, cm_out0, cm_out1, nf, root]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use halo2_proofs::dev::MockProver;

    fn verify<const N: usize>(k: u32, circuit: &impl Circuit<Fp>, expected: [Fp; N]) {
        let columns: Vec<_> = expected.map(|word| vec![word]).into();
        let prover = MockProver::run(k, circuit, columns.clone()).expect("public input layout");
        prover.assert_satisfied();
        for i in 0..N {
            let mut different = columns.clone();
            different[i][0] += Fp::one();
            let prover = MockProver::run(k, circuit, different).expect("same column layout");
            assert!(prover.verify().is_err(), "public column {i} must match");
        }
    }

    #[test]
    fn opening_matches_the_two_word_reference() {
        verify(7, &CommitOpenPoseidon, [samples::commitment()]);
    }

    #[test]
    fn ordered_path_matches_the_reference_root() {
        verify(10, &Merkle2Poseidon, [merkle2_poseidon_sample_root()]);
    }

    #[test]
    fn vote_publishes_both_commitment_and_root() {
        verify(10, &VoteBoolCommitMerklePoseidon::<8>, samples::vote(8));
        verify(11, &VoteBoolCommitMerklePoseidon::<16>, samples::vote(16));
        let (vote, rho, siblings, _) = vote_bool_commit_merkle8_sample_inputs();
        let commitment = pow5::hash(vote, rho);
        let root = siblings.into_iter().fold(commitment, pow5::hash);
        verify(10, &VoteBoolCommitMerkle8, [commitment, root]);
    }

    #[test]
    fn transfer_exposes_all_six_columns_and_checks_both_paths() {
        verify(
            11,
            &AnonTransfer2x2CommitMerklePoseidon::<8>,
            samples::transfer(8),
        );
        verify(
            12,
            &AnonTransfer2x2CommitMerklePoseidon::<16>,
            samples::transfer(16),
        );
    }
}
