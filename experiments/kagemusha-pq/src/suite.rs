//! Recursive Poseidon2 hashing for the isolated wallet proof.
//!
//! The recursion gadgets in qp-plonky2 1.6 use an overwrite sponge and
//! length-tagged Merkle leaves. The standalone Poseidon2 hash instead uses
//! additive absorption and padding. Only its permutation is shared here.

use plonky2::{
    field::{
        extension::{Extendable, quadratic::QuadraticExtension},
        types::Field,
    },
    hash::{
        hash_types::{HashOut, NUM_HASH_OUT_ELTS},
        hashing::{PlonkyPermutation, compress, hash_leaf, hash_n_to_hash_no_pad},
        poseidon2::{Poseidon2Hash, Poseidon2Permutation},
    },
    iop::target::{BoolTarget, Target},
    plonk::{
        circuit_builder::CircuitBuilder,
        circuit_data::CircuitConfig,
        config::{AlgebraicHasher, GenericConfig, Hasher},
    },
};

use crate::F;

/// Goldilocks with a quadratic extension and a common native and recursive hash.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Config;

impl GenericConfig<2> for Config {
    type F = F;
    type FE = QuadraticExtension<F>;
    type Hasher = H;
    type InnerHasher = H;
}

/// Poseidon2 in the modes used by the recursive verifier. Callers of
/// `hash_no_pad` must fix the input length and separate statement domains.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) struct H;

impl Hasher<F> for H {
    const HASH_SIZE: usize = <Poseidon2Hash as Hasher<F>>::HASH_SIZE;
    type Hash = HashOut<F>;
    type Permutation = Poseidon2Permutation<F>;

    fn hash_no_pad(input: &[F]) -> Self::Hash {
        hash_n_to_hash_no_pad::<F, Self::Permutation>(input)
    }

    fn hash_leaf(input: &[F]) -> Self::Hash {
        hash_leaf::<F, Self::Permutation>(input)
    }

    fn two_to_one(left: Self::Hash, right: Self::Hash) -> Self::Hash {
        compress::<F, Self::Permutation>(left, right)
    }
}

impl AlgebraicHasher<F> for H {
    type AlgebraicPermutation = Poseidon2Permutation<Target>;

    fn permute_swapped<const D: usize>(
        mut inputs: Self::AlgebraicPermutation,
        swap: BoolTarget,
        builder: &mut CircuitBuilder<F, D>,
    ) -> Self::AlgebraicPermutation
    where
        F: Extendable<D>,
    {
        // The upstream Poseidon2 gate ignores its swap argument. Constrain
        // both child positions before the gate for every Merkle path bit.
        // Plain sponge calls pass the builder's constant false target.
        let no_swap = builder._false();
        if swap != no_swap {
            builder.assert_bool(swap);
            for i in 0..NUM_HASH_OUT_ELTS {
                let j = i + NUM_HASH_OUT_ELTS;
                let left = inputs.as_ref()[i];
                let right = inputs.as_ref()[j];
                let delta = builder.sub(right, left);
                inputs.set_elt(builder.mul_add(swap.target, delta, left), i);
                inputs.set_elt(
                    builder.arithmetic(F::NEG_ONE, F::ONE, swap.target, delta, right),
                    j,
                );
            }
        }
        <Poseidon2Hash as AlgebraicHasher<F>>::permute_swapped(inputs, no_swap, builder)
    }
}

/// ZK recursion with a 128-bit target under the backend's conjectured FRI
/// estimate. This setting alone does not establish quantum security.
pub(crate) fn config() -> CircuitConfig {
    // Use exactly the width needed by the Poseidon2 gate
    // (130 wires, including 24 routed inputs and outputs).
    let mut config = CircuitConfig::standard_recursion_zk_config();
    config.num_wires = 130;
    config.security_bits = 128;
    // Shorter folds reduce the number of opened values, and therefore ZK rows.
    config.fri_config.reduction_strategy =
        plonky2::fri::FriReductionStrategy::ConstantArityBits(3, 3);
    config.fri_config.rate_bits = 3;
    config.fri_config.num_query_rounds = 43;
    // One bit keeps the recursive grinding check to one 63-bit range gate.
    config.fri_config.proof_of_work_bits = 1;
    config
}

#[cfg(test)]
mod tests {
    use plonky2::{
        gates::{gate::Gate, poseidon2::Poseidon2Gate},
        hash::merkle_proofs::MerkleProofTarget,
        iop::witness::{PartialWitness, WitnessWrite},
    };

    use super::*;

    #[test]
    fn recursive_config_fits_poseidon2() {
        let c = config();
        c.validate();
        let gate = Poseidon2Gate::<F, 2>::new();
        assert!(c.zero_knowledge);
        assert!(c.num_wires >= gate.num_wires());
        assert!(c.num_routed_wires >= Poseidon2Gate::<F, 2>::W_EXT_SBOX);
        assert!(c.max_quotient_degree_factor >= gate.degree());
        assert_eq!(c.security_bits, 128);
        assert_eq!(c.fri_config.rate_bits, 3);
        assert_eq!(c.fri_config.num_query_rounds, 43);
        assert_eq!(c.fri_config.proof_of_work_bits, 1);
    }

    #[test]
    fn native_and_circuit_agree_on_partial_blocks_and_both_merkle_directions() {
        // One full block followed by a partial block, including a trailing zero.
        let mut left = (1..=10).map(F::from_canonical_u32).collect::<Vec<_>>();
        let unextended = H::hash_leaf(&left);
        left.push(F::ZERO);
        let mut right = left.clone();
        right[0] = F::ZERO;
        let leaves = [H::hash_leaf(&left), H::hash_leaf(&right)];
        let root = H::two_to_one(leaves[0], leaves[1]);
        assert_ne!(leaves[0], unextended);
        assert_ne!(leaves[0], H::hash_no_pad(&left));
        assert_ne!(root, H::two_to_one(leaves[1], leaves[0]));
        let pair = [leaves[0].elements, leaves[1].elements].concat();
        assert_eq!(root, H::hash_no_pad(&pair));
        assert_ne!(root, H::hash_leaf(&pair));

        let mut b = CircuitBuilder::<F, 2>::new(config());
        let data = b.add_virtual_targets(left.len());
        let index = b.add_virtual_bool_target_safe();
        let sibling = b.add_virtual_hash();
        let root_target = b.constant_hash(root);
        b.verify_merkle_proof::<H>(
            data.clone(),
            &[index],
            root_target,
            &MerkleProofTarget {
                siblings: vec![sibling],
            },
        );
        let digest = b.hash_n_to_hash_no_pad::<H>(data.clone());
        b.register_public_inputs(&digest.elements);
        let circuit = b.build::<Config>();
        for (i, values) in [left, right].iter().enumerate() {
            let mut witness = PartialWitness::new();
            witness.set_target_arr(&data, values).unwrap();
            witness.set_bool_target(index, i == 1).unwrap();
            witness.set_hash_target(sibling, leaves[1 - i]).unwrap();
            let proof = circuit.prove(witness).unwrap();
            assert_eq!(proof.public_inputs, H::hash_no_pad(values).elements);
            circuit.verify(proof).unwrap();
        }
    }
}
