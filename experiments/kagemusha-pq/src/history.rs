//! Bounded public history for the isolated recursive wallet proof.
//!
//! Event zero is Bootstrap. A wallet exhausts its capacity after seven more
//! events. Every proof exposes occupied wallet slots, sequences and linkable
//! head commitments. Two disconnected recipients can see conflicting branches
//! until their proofs meet. A conflict then prevents a joint continuation or
//! settlement, so an offline recipient can lose availability of those funds.

use plonky2::{
    field::{extension::Extendable, types::Field},
    hash::hash_types::{HashOut, HashOutTarget},
    iop::target::{BoolTarget, Target},
};

use crate::{B, F};

/// Number of distinct wallet slots in one independently enrolled group.
pub(crate) const WALLETS: usize = 4;
/// Number of events per wallet, including its Bootstrap.
pub(crate) const EVENTS: usize = 8;
/// Public heads in wallet-major order, indexed by slot * EVENTS + sequence.
pub(crate) const COUNT: usize = WALLETS * EVENTS;

// In Goldilocks, W = 7 is a quadratic nonresidue. Thus x² - W y² is zero
// exactly when x and y are both zero. Apply twice to test all four elements
// without using a probabilistic projection or four separate inversions.
fn occupancy(b: &mut B, hash: HashOutTarget) -> Target {
    let pair = |b: &mut B, x, y| {
        let square = b.square(x);
        b.arithmetic(-<F as Extendable<2>>::W, F::ONE, y, y, square)
    };
    let [x, y, z, w] = hash.elements;
    let left = pair(b, x, y);
    let right = pair(b, z, w);
    pair(b, left, right)
}

/// Extend authenticated histories with the caller's operation-bound head.
/// The caller binds the slot and sequence to the transition, masks the own
/// history on Bootstrap, and identifies the only event that imports a peer.
pub(crate) fn extend(
    b: &mut B,
    own: [HashOutTarget; COUNT],
    peer: [HashOutTarget; COUNT],
    receiver: BoolTarget,
    slot: Target,
    seq: Target,
    head: HashOutTarget,
) -> [HashOutTarget; COUNT] {
    b.assert_bool(receiver);
    let zero = b.zero();
    let new_head = occupancy(b, head);
    let empty = b.is_equal(new_head, zero);
    b.assert_zero(empty.target);

    // The two bounded decompositions give one unique insertion index. Split
    // the one-hot vector a bit at a time, sharing all lower-bit products.
    const { assert!(WALLETS.is_power_of_two() && EVENTS.is_power_of_two()) };
    let low = b.split_le(seq, EVENTS.ilog2() as usize);
    let high = b.split_le(slot, WALLETS.ilog2() as usize);
    let mut insert = [zero; COUNT];
    insert[0] = b.one();
    for (bit, selector) in low.into_iter().chain(high).enumerate() {
        let stride = 1 << bit;
        for i in 0..stride {
            let upper = b.mul(selector.target, insert[i]);
            insert[i] = b.sub(insert[i], upper);
            insert[stride + i] = upper;
        }
    }

    std::array::from_fn(|i| {
        let local = occupancy(b, own[i]);
        let remote = occupancy(b, peer[i]);
        let incoming = b.mul(receiver.target, remote);
        let overlap = b.mul(local, incoming);
        let free = b.is_equal(local, zero);
        let import = b.mul(receiver.target, free.target);
        // Even an identical existing head cannot be inserted twice.
        for occupied in [local, incoming] {
            let reused = b.mul(insert[i], occupied);
            b.assert_zero(reused);
        }
        HashOutTarget {
            elements: std::array::from_fn(|j| {
                let a = own[i].elements[j];
                let p = peer[i].elements[j];
                // Occupancy values need only be nonzero. Compare the actual
                // heads limb by limb, even if their occupancy values coincide.
                b.conditional_assert_eq(overlap, a, p);
                let inherited = b.mul_add(import, p, a);
                b.mul_add(insert[i], head.elements[j], inherited)
            }),
        }
    })
}

/// Merge an independently verified proof's history at settlement. The caller
/// must serialize and durably commit accepted histories across settlements.
/// A conflict anywhere leaves the entire in-memory history unchanged.
pub(crate) fn merge(
    accepted: &mut [HashOut<F>; COUNT],
    history: &[HashOut<F>; COUNT],
) -> anyhow::Result<()> {
    for (i, (&old, &new)) in accepted.iter().zip(history).enumerate() {
        anyhow::ensure!(
            old == HashOut::ZERO || new == HashOut::ZERO || old == new,
            "conflicting wallet history at slot {}, sequence {}",
            i / EVENTS,
            i % EVENTS
        );
    }
    for (old, new) in accepted.iter_mut().zip(history) {
        if *old == HashOut::ZERO {
            *old = *new;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use plonky2::{
        iop::witness::{PartialWitness, WitnessWrite},
        plonk::{circuit_data::CircuitConfig, config::PoseidonGoldilocksConfig},
    };

    use super::*;

    #[test]
    fn settlement_is_idempotent_and_conflicts_cannot_partially_commit() {
        let mut accepted = [HashOut::ZERO; COUNT];
        accepted[EVENTS] = [F::ZERO, F::ZERO, F::ZERO, F::ONE].into();
        accepted[COUNT - 1] = [F::ONE; 4].into();
        let original = accepted;
        let mut incoming = [HashOut::ZERO; COUNT];
        incoming[0] = [F::ONE, -F::ONE, F::ZERO, F::ZERO].into();
        incoming[COUNT - 1] = original[COUNT - 1];
        for j in 0..4 {
            let mut conflict = incoming;
            conflict[COUNT - 1].elements[j] = -F::ONE;
            assert!(merge(&mut accepted, &conflict).is_err());
            assert_eq!(accepted, original);
        }
        merge(&mut accepted, &incoming).unwrap();
        merge(&mut accepted, &incoming).unwrap();
        let mut expected = original;
        expected[0] = incoming[0];
        assert_eq!(accepted, expected);
    }

    #[test]
    fn recursive_union_checks_whole_heads_and_insertion_bounds() {
        let mut b = B::new(CircuitConfig::standard_recursion_config());
        let own = std::array::from_fn(|_| b.add_virtual_hash());
        let peer = std::array::from_fn(|_| b.add_virtual_hash());
        let receiver = b.add_virtual_bool_target_unsafe();
        let slot = b.add_virtual_target();
        let seq = b.add_virtual_target();
        let head = b.add_virtual_hash();
        for entry in extend(&mut b, own, peer, receiver, slot, seq, head) {
            b.register_public_inputs(&entry.elements);
        }
        let data = b.build::<PoseidonGoldilocksConfig>();

        let empty = [HashOut::ZERO; COUNT];
        let mut local = empty;
        local[0] = [F::ONE; 4].into();
        local[1] = [F::ZERO, F::ZERO, F::ZERO, F::ONE].into();
        let mut remote = empty;
        remote[0] = local[0];
        remote[EVENTS] = [F::ONE, -F::ONE, F::ZERO, F::ZERO].into();
        let next = [F::ZERO, F::ZERO, F::ONE, -F::ONE].into();
        let prove = |other: [HashOut<F>; COUNT], receive, wallet, event, value| {
            let mut witness = PartialWitness::new();
            for (target, hash) in own
                .into_iter()
                .zip(local)
                .chain(peer.into_iter().zip(other))
            {
                witness.set_hash_target(target, hash).unwrap();
            }
            witness.set_bool_target(receiver, receive).unwrap();
            witness
                .set_target(slot, F::from_canonical_usize(wallet))
                .unwrap();
            witness
                .set_target(seq, F::from_canonical_usize(event))
                .unwrap();
            witness.set_hash_target(head, value).unwrap();
            let proof = data.prove(witness).ok()?;
            let output = proof.public_inputs.clone();
            data.verify(proof).ok()?;
            Some(output)
        };
        let mut expected = local;
        expected[EVENTS] = remote[EVENTS];
        expected[COUNT - 1] = next;
        let flatten = |entries: [HashOut<F>; COUNT]| {
            entries
                .into_iter()
                .flat_map(|h| h.elements)
                .collect::<Vec<_>>()
        };
        assert_eq!(prove(remote, true, 3, 7, next).unwrap(), flatten(expected));
        expected = local;
        expected[2] = next;
        assert_eq!(prove(remote, false, 0, 2, next).unwrap(), flatten(expected));

        for j in 0..4 {
            let mut conflict = remote;
            // The sign change preserves the occupancy polynomial.
            conflict[0].elements[j] = -F::ONE;
            assert!(prove(conflict, true, 0, 2, next).is_none());
        }
        assert!(prove(remote, true, 0, 1, local[1]).is_none());
        assert!(prove(remote, true, 1, 0, remote[EVENTS]).is_none());
        assert!(prove(remote, true, 0, 2, HashOut::ZERO).is_none());
        assert!(prove(remote, true, WALLETS, 2, next).is_none());
        assert!(prove(remote, true, 1, EVENTS, next).is_none());
    }
}
