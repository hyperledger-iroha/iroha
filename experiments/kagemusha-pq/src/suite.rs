//! Recursive Poseidon2 hashing for the isolated wallet proof.
//!
//! The recursion gadgets in qp-plonky2 1.6 use an overwrite sponge and
//! length-tagged Merkle leaves. The standalone Poseidon2 hash instead uses
//! additive absorption and padding. Only its permutation is shared here.

use plonky2::{
    field::extension::{Extendable, quadratic::QuadraticExtension},
    hash::{
        hash_types::HashOut,
        hashing::{compress, hash_leaf, hash_n_to_hash_no_pad},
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

mod serializer;
mod thirds;
pub(crate) use serializer::WalletGates;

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
        inputs: Self::AlgebraicPermutation,
        swap: BoolTarget,
        builder: &mut CircuitBuilder<F, D>,
    ) -> Self::AlgebraicPermutation
    where
        F: Extendable<D>,
    {
        thirds::permute(inputs, swap, builder)
    }
}

/// ZK recursion with a 128-bit target under the backend's conjectured FRI
/// estimate. This setting alone does not establish quantum security.
pub(crate) fn config() -> CircuitConfig {
    // Keep the full permutation, using three narrower degree-seven rows.
    let mut config = CircuitConfig::standard_recursion_zk_config();
    config.num_wires = thirds::WIRES;
    config.num_routed_wires = 40;
    config.security_bits = 128;
    // Three arity-16 folds at 32,768 rows. The final commitment has degree bound 128.
    config.fri_config.reduction_strategy =
        plonky2::fri::FriReductionStrategy::ConstantArityBits(4, 3);
    // Spend more work on the expanded domain to shorten each proof.
    // The conjectured query estimate is 6 * 22 bits before grinding.
    config.fri_config.rate_bits = 6;
    // Open to a single root. Shared upper siblings are encoded only once.
    config.fri_config.cap_height = 0;
    config.fri_config.num_query_rounds = 22;
    // Retain the one-bit grinding check with the narrower routed width.
    config.fri_config.proof_of_work_bits = 1;
    config
}

#[cfg(test)]
mod tests {
    use plonky2::{
        field::types::Field,
        gates::gate::Gate,
        hash::merkle_proofs::MerkleProofTarget,
        iop::witness::{PartialWitness, WitnessWrite},
    };

    use super::*;

    #[test]
    fn recursive_config_fits_poseidon2() {
        let c = config();
        c.validate();
        let gate = thirds::PhaseGate::Middle;
        assert!(c.zero_knowledge);
        assert_eq!(
            c.num_wires,
            <thirds::PhaseGate as Gate<F, 2>>::num_wires(&gate)
        );
        assert!(c.num_routed_wires >= 25);
        assert!(c.max_quotient_degree_factor >= <thirds::PhaseGate as Gate<F, 2>>::degree(&gate));
        assert_eq!(c.security_bits, 128);
        assert_eq!(c.num_routed_wires, 40);
        assert_eq!(c.fri_config.cap_height, 0);
        assert_eq!(c.fri_config.rate_bits, 6);
        assert_eq!(c.fri_config.num_query_rounds, 22);
        assert_eq!(c.fri_config.proof_of_work_bits, 1);
        let params = c.fri_config.fri_params(15, true);
        assert_eq!(params.reduction_arity_bits, [4; 3]);
        assert_eq!(params.lde_size(), 1 << 21);
        assert_eq!(c.num_wires, 53);
        assert!(c.fri_config.num_query_rounds * c.fri_config.rate_bits >= c.security_bits);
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
