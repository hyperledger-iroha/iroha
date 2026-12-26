//! Hiding WHIR tensor openings with independently verifiable Norito records.
#![forbid(unsafe_code)]

use p3_challenger::DuplexChallenger;
use p3_field::extension::BinomialExtensionField;
use p3_goldilocks::{Goldilocks as F, Poseidon2Goldilocks};
use p3_whir::parameters::{FoldingFactor, ProtocolParameters, SecurityAssumption};
use p3_whir::pcs::zk::{ZkParameters, ZkWhirConfig};

use anyhow::{Context, Result, ensure};
use p3_challenger::CanObserve;
use p3_commit::{Mmcs, MultilinearPcs};
use p3_dft::Radix2DFTSmallBatch;
use p3_field::{Field, PrimeCharacteristicRing, PrimeField64};
use p3_goldilocks::default_goldilocks_poseidon2_16;
use p3_merkle_tree::MerkleTreeMmcs;
use p3_multilinear_util::{point::Point, poly::Poly};
use p3_symmetric::{PaddingFreeSponge, TruncatedPermutation};
use p3_whir::{HidingWhirPcs, HidingWhirProverData, ZkWhirProof};
use rand::{
    SeedableRng,
    rngs::{StdRng, SysRng},
};
use std::time::Instant;

type E = BinomialExtensionField<F, 4>;
type Challenger = DuplexChallenger<F, Poseidon2Goldilocks<16>, 16, 8>;
type Config = ZkWhirConfig<E, F, Challenger>;

type Perm = Poseidon2Goldilocks<16>;
type Hash = PaddingFreeSponge<Perm, 16, 8, 8>;
type Compress = TruncatedPermutation<Perm, 2, 8, 16>;
type Packed = <F as Field>::Packing;
type Tree = MerkleTreeMmcs<Packed, Packed, Hash, Compress, 2, 8>;
type Dft = Radix2DFTSmallBatch<F>;
type Scheme = HidingWhirPcs<E, F, Dft, Tree, Challenger, StdRng>;
type Proof = ZkWhirProof<F, E, Tree>;
type Cap = <Tree as Mmcs<F>>::Commitment;

mod ledger;
mod wire;
pub use wire::{MAX_RECORD_BYTES, verify_record};

fn params() -> ProtocolParameters {
    ProtocolParameters {
        security_level: 144,
        pow_bits: 0,
        round_log_inv_rates: vec![4, 6],
        folding_factor: FoldingFactor::PerRound(vec![6, 5, 4]),
        soundness_type: SecurityAssumption::JohnsonBound,
        starting_log_inv_rate: 1,
    }
}

fn masks() -> ZkParameters {
    ZkParameters {
        ell_zk: 3,
        mask_log_inv_rate: 3,
    }
}

fn parameters(n: usize) -> Result<(Config, Tree)> {
    ensure!((19..=21).contains(&n), "unsupported arity");
    let config = Config::new(n, params(), masks())?;
    config.validate_initial_claims(4)?;
    let budget = config.randomized_terminal();
    ensure!(
        config.max_pow_bits() == 0 && budget.pow_bits == 0,
        "unexpected grinding requirement"
    );
    ensure!(
        config.mask_queries() >= 22 && config.oracle_randomness().iter().all(|&q| q >= 22),
        "insufficient queries"
    );
    let report = config.hiding_base_case_security_report();
    ensure!(
        report
            .round_by_round
            .proven_bits()
            .is_some_and(|v| v >= 128.),
        "missing hiding base-case bound"
    );
    let tree = Tree::new(
        Hash::new(default_goldilocks_poseidon2_16()),
        Compress::new(default_goldilocks_poseidon2_16()),
        0,
    );
    Ok((config, tree))
}

fn scheme(n: usize) -> Result<Scheme> {
    let (config, tree) = parameters(n)?;
    let rng =
        StdRng::try_from_rng(&mut SysRng).map_err(|_| anyhow::anyhow!("OS entropy unavailable"))?;
    Ok(Scheme::new(config, Dft::default(), tree, rng))
}

// The library takes a single PCS object for both roles. Keep the verifier
// private to this function. Its RNG slot is unused by the verification API.
// The only constructor returning a prover requires new OS entropy.
fn public_check(
    config: Config,
    tree: Tree,
    root: &Cap,
    points: Vec<Point<E>>,
    proof: &Proof,
) -> Result<()> {
    let n = config.num_variables();
    let verifier = Scheme::new(config, Dft::default(), tree, StdRng::from_seed([0; 32]));
    ensure!(
        verifier
            .verify(root, proof, &mut transcript(n), points)
            .is_ok(),
        "WHIR verification failed"
    );
    Ok(())
}

fn transcript(n: usize) -> Challenger {
    let mut ch = Challenger::new(default_goldilocks_poseidon2_16());
    for &b in b"WHIR-HVZK-P3-080-GL4-X4-7-J144-654" {
        ch.observe(F::new(u64::from(b)));
    }
    ch.observe(F::new(n as u64));
    ch
}

fn base(x: u64) -> Result<F> {
    ensure!(x < F::ORDER_U64, "noncanonical Goldilocks limb");
    Ok(F::new(x))
}

// The quadratic generator is the square of X in F[X]/(X^4-7).
fn embed([a, b]: [u64; 2]) -> Result<E> {
    Ok(E::new([base(a)?, F::ZERO, base(b)?, F::ZERO]))
}

fn point(words: &[[u64; 2]], n: usize) -> Result<Point<E>> {
    ensure!(words.len() == n, "wrong point dimension");
    // The p3 evaluation table is lexicographic. Its final point coordinate
    // indexes adjacent values, whereas the caller lists that coordinate first.
    Ok(Point::new(
        words
            .iter()
            .rev()
            .copied()
            .map(embed)
            .collect::<Result<_>>()?,
    ))
}

/// One private table, one commitment and a single use of its hiding budget.
pub struct Committed {
    scheme: Scheme,
    root: Cap,
    data: HidingWhirProverData<F, E, Tree>,
    transcript: Challenger,
    commit_us: u128,
}

/// Commit one 19- to 21-variable multilinear evaluation table.
pub fn commit(coefficients: Vec<u64>) -> Result<Committed> {
    let start = Instant::now();
    ensure!(coefficients.len().is_power_of_two(), "bad table size");
    let n = coefficients.len().ilog2() as usize;
    let scheme = scheme(n)?;
    let input = Poly::new(
        coefficients
            .into_iter()
            .map(base)
            .collect::<Result<Vec<_>>>()?,
    );
    let mut transcript = transcript(n);
    let (root, data) = scheme
        .commit(input, &mut transcript)
        .context("commitment")?;
    ensure!(root.num_roots() == 1);
    Ok(Committed {
        scheme,
        root,
        data,
        transcript,
        commit_us: start.elapsed().as_micros(),
    })
}

impl Committed {
    /// The public 8-word commitment for a caller binding it to a larger statement.
    pub fn commitment(&self) -> [u64; 8] {
        self.root.roots()[0].map(|x| x.as_canonical_u64())
    }

    /// Consume the private commitment once. Return only the public opening.
    pub fn prove_record(
        self,
        raw_points: &[Vec<[u64; 2]>],
        raw_expected: &[[u64; 2]],
    ) -> Result<Vec<u8>> {
        let public_root = self.commitment();
        let (points, expected) = (raw_points, raw_expected);
        let Self {
            scheme: pcs,
            root,
            data,
            mut transcript,
            commit_us,
        } = self;
        let start = Instant::now();
        let n = pcs.num_vars();
        let count = points.len();
        ensure!(
            matches!(count, 2 | 4) && count == expected.len(),
            "invalid batch"
        );
        pcs.config.validate_initial_claims(count)?;
        let points = points
            .iter()
            .map(|p| point(p, n))
            .collect::<Result<Vec<_>>>()?;
        let expected = expected
            .iter()
            .copied()
            .map(embed)
            .collect::<Result<Vec<_>>>()?;
        let mut proof = pcs
            .open(data, points.clone(), &mut transcript)
            .context("hiding opening")?;
        let open_us = start.elapsed().as_micros();
        drop(pcs);
        let start = Instant::now();
        let (config, tree) = parameters(n)?;
        let verify = |proof: &Proof| {
            public_check(config.clone(), tree.clone(), &root, points.clone(), proof)
        };
        ensure!(proof.evals == expected, "caller projection mismatch");
        ensure!(verify(&proof).is_ok(), "WHIR verification failed");
        let verify_us = start.elapsed().as_micros();
        for (i, &original) in expected.iter().enumerate() {
            proof.evals[i] += E::ONE;
            ensure!(verify(&proof).is_err(), "altered evaluation accepted");
            proof.evals[i] = original;
        }
        ledger::record(&root, &proof);
        println!(
            "whir_verify n={n} points={count} verified=true altered_rejected={count} commit_us={commit_us} open_us={open_us} verify_us={verify_us} phase_target={} oracle_queries={:?} mask_queries={} max_pow_bits={} terminal_pow_bits={}",
            params().security_level,
            config.oracle_randomness(),
            config.mask_queries(),
            config.max_pow_bits(),
            config.randomized_terminal().pow_bits
        );
        let start = Instant::now();
        let bytes = wire::encode(n, &proof)?;
        let encode_us = start.elapsed().as_micros();
        let start = Instant::now();
        verify_record(&bytes, public_root, raw_points, raw_expected)?;
        println!(
            "whir_record n={n} points={count} bytes={} encode_us={encode_us} decode_verify_us={} root_external=true",
            bytes.len(),
            start.elapsed().as_micros()
        );
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod order;
