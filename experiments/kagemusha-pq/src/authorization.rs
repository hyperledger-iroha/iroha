//! A separate Lamport verification key for each of eight wallet transitions.
//!
//! The signed grant commits the tree root. The private signature opens one
//! half of each pair and supplies the other half's public hash. All 256
//! choices, their order and the path to the root are checked in the circuit.
//! The volatile signer enforces sequencing only while this instance survives.
//! TODO: reserve each intent durably in rollback-resistant custody before
//! releasing a witness. A copied software signer can authorize both branches.

use anyhow::{Context, Result, anyhow, ensure};
use plonky2::{
    field::types::{Field, Field64, PrimeField64},
    hash::{
        hash_types::HashOutTarget, hashing::PlonkyPermutation, poseidon2::Poseidon2Permutation,
    },
    iop::{
        target::{BoolTarget, Target},
        witness::{PartialWitness, WitnessWrite},
    },
    plonk::config::{AlgebraicHasher, Hasher},
};
use zeroize::{Zeroize, Zeroizing};

use crate::{
    B, F,
    history::EVENTS,
    relation::{Digest, hash},
    suite::H,
};

const HALF: u32 = 201;
const KEY: u32 = 202;
const NODE: u32 = 203;
const BITS: usize = 256;
const DEPTH: usize = 3;
const _: () = assert!(EVENTS == 1 << DEPTH);
const _: () = assert!(Poseidon2Permutation::<F>::RATE == 8);

type Secrets = Zeroizing<Vec<[u8; 32]>>;

// Sample each field word uniformly. Rejection preserves the entire canonical
// interval, including values with the top bit set.
fn generate_secrets() -> Result<Secrets> {
    let entropy = || anyhow!("Lamport entropy unavailable");
    let mut secrets = Zeroizing::new(vec![[0u8; 32]; 2 * BITS]);
    let bytes = secrets.as_flattened_mut();
    getrandom::fill(bytes).map_err(|_| entropy())?;
    for word in bytes.as_chunks_mut::<8>().0 {
        while u64::from_le_bytes(*word) >= F::ORDER {
            getrandom::fill(word).map_err(|_| entropy())?;
        }
    }
    Ok(secrets)
}

fn fields(secret: &[u8; 32]) -> [F; 4] {
    let words = secret.as_chunks::<8>().0;
    std::array::from_fn(|i| F::from_canonical_u64(u64::from_le_bytes(words[i])))
}

fn public_half(seq: usize, position: usize, secret: &[u8; 32]) -> Digest {
    let mut block = [F::ZERO; 8];
    block[0] = F::from_canonical_u32(HALF);
    block[1] = F::from_canonical_usize(seq);
    block[2] = F::from_canonical_usize(position / 2);
    block[3] = F::from_canonical_usize(position % 2);
    block[4..].copy_from_slice(&fields(secret));
    let result = H::hash_no_pad(&block);
    for word in &mut block[4..] {
        word.0.zeroize();
    }
    result
}

fn public_key(seq: usize, secrets: &Secrets) -> Digest {
    // A complete header block aligns each ordered pair to one sponge block.
    let mut header = [F::ZERO; 7];
    header[0] = F::from_canonical_usize(seq);
    let mut pairs = Vec::with_capacity(8 * BITS);
    for (position, secret) in secrets.iter().enumerate() {
        pairs.extend(public_half(seq, position, secret).elements);
    }
    hash(KEY, &[&header, &pairs])
}

/// Private, fixed-shape authorization witness. Never serialized into a payment.
pub(crate) struct Signature {
    selected: Secrets,
    other: Vec<Digest>,
    path: [Digest; DEPTH],
}

impl Signature {
    fn for_retry(&self) -> Self {
        Self {
            selected: self.selected.clone(),
            other: self.other.clone(),
            path: self.path,
        }
    }

    #[cfg(test)]
    pub(crate) fn tampered_for_test(&self) -> Self {
        let mut bad = self.for_retry();
        let word = &mut bad.selected[0].as_chunks_mut::<8>().0[0];
        *word = ((u64::from_le_bytes(*word) + 1) % F::ORDER).to_le_bytes();
        bad
    }
}

/// In-memory key custody. Only the most recent, identical intent is retryable.
pub(crate) struct Signer {
    unused: [Option<Secrets>; EVENTS],
    tree: [Digest; 2 * EVENTS],
    last: Option<(u32, Digest, Signature)>,
}

impl Signer {
    pub(crate) fn generate() -> Result<Self> {
        let mut unused = std::array::from_fn(|_| None);
        let mut tree = [Digest::ZERO; 2 * EVENTS];
        for (seq, key) in unused.iter_mut().enumerate() {
            let secrets = generate_secrets()?;
            tree[EVENTS + seq] = public_key(seq, &secrets);
            *key = Some(secrets);
        }
        for level in 0..DEPTH {
            let width = EVENTS >> (level + 1);
            for i in width..2 * width {
                tree[i] = hash(
                    NODE,
                    &[
                        &[F::from_canonical_usize(level)],
                        &tree[2 * i].elements,
                        &tree[2 * i + 1].elements,
                    ],
                );
            }
        }
        Ok(Self {
            unused,
            tree,
            last: None,
        })
    }

    pub(crate) fn root(&self) -> Digest {
        self.tree[1]
    }

    /// A signature has been released but the matching proof has not committed.
    pub(crate) fn reserved_after(&self, committed: u32) -> bool {
        self.last
            .as_ref()
            .is_some_and(|(seq, _, _)| *seq > committed)
    }

    pub(crate) fn authorize(&mut self, seq: u32, message: Digest) -> Result<Signature> {
        let index = usize::try_from(seq)?;
        ensure!(index < EVENTS, "exhausted Lamport keys");
        if let Some((prior, signed, signature)) = &self.last {
            if seq == *prior {
                ensure!(*signed == message, "conflicting Lamport retry");
                return Ok(signature.for_retry());
            }
            ensure!(seq == prior + 1, "wrong Lamport sequence");
        } else {
            ensure!(seq == 0, "expected Bootstrap authorization");
        }
        let secrets = self.unused[index].take().context("Lamport key consumed")?;
        let mut selected = Zeroizing::new(vec![[0u8; 32]; BITS]);
        let mut other = Vec::with_capacity(BITS);
        for (i, output) in selected.iter_mut().enumerate() {
            let word = message.elements[i / 64].to_canonical_u64();
            let side = ((word >> (i % 64)) & 1) as usize;
            let position = 2 * i + side;
            *output = secrets[position];
            other.push(public_half(index, position ^ 1, &secrets[position ^ 1]));
        }
        // Drop both halves of the consumed key. Only the authorized openings
        // survive for retry, and even those are erased on the next event.
        drop(secrets);
        let signature = Signature {
            selected,
            other,
            path: std::array::from_fn(|level| self.tree[((EVENTS + index) >> level) ^ 1]),
        };
        self.last = Some((seq, message, signature.for_retry()));
        Ok(signature)
    }

    #[cfg(test)]
    pub(crate) fn snapshot_for_test(&self) -> Self {
        Self {
            unused: self.unused.clone(),
            tree: self.tree,
            last: self
                .last
                .as_ref()
                .map(|(seq, digest, signature)| (*seq, *digest, signature.for_retry())),
        }
    }
}

// split_le binds the sum modulo Goldilocks. Exclude every integer at or
// above p = 0xffffffff00000001 by allowing high = 0xffffffff only if low = 0.
fn require_canonical(b: &mut B, bits: &[BoolTarget]) {
    let low = b.le_sum(bits[..32].iter());
    let high = b.le_sum(bits[32..].iter());
    let max = b.constant(F::from_canonical_u32(u32::MAX));
    let boundary = b.is_equal(high, max);
    let zero = b.zero();
    b.conditional_assert_eq(boundary.target, low, zero);
}

/// Lamport signature and depth-three authentication path in the step circuit.
pub(crate) struct Targets {
    pairs: Vec<(HashOutTarget, HashOutTarget)>,
    path: [HashOutTarget; DEPTH],
}

impl Targets {
    pub(crate) fn new(b: &mut B) -> Self {
        Self {
            pairs: (0..BITS)
                .map(|_| (b.add_virtual_hash(), b.add_virtual_hash()))
                .collect(),
            path: std::array::from_fn(|_| b.add_virtual_hash()),
        }
    }

    pub(crate) fn set(&self, pw: &mut PartialWitness<F>, signature: &Signature) -> Result<()> {
        ensure!(
            signature.selected.len() == BITS && signature.other.len() == BITS,
            "wrong Lamport witness length"
        );
        for (i, &(selected, other)) in self.pairs.iter().enumerate() {
            pw.set_hash_target(selected, fields(&signature.selected[i]).into())?;
            pw.set_hash_target(other, signature.other[i])?;
        }
        for (target, sibling) in self.path.into_iter().zip(signature.path) {
            pw.set_hash_target(target, sibling)?;
        }
        Ok(())
    }

    pub(crate) fn constrain(
        &self,
        b: &mut B,
        seq: Target,
        message: HashOutTarget,
        tree: HashOutTarget,
    ) {
        let directions = b.split_le(seq, DEPTH);
        let mut bits = Vec::with_capacity(BITS);
        for word in message.elements {
            let row = b.split_le(word, 64);
            require_canonical(b, &row);
            bits.extend(row);
        }
        let half = b.constant(F::from_canonical_u32(HALF));
        let key = b.constant(F::from_canonical_u32(KEY));
        let zero = b.zero();
        let mut state = b.permute::<H>(Poseidon2Permutation::new(
            [key, seq].into_iter().chain(std::iter::repeat(zero)),
        ));
        // Absorb each pair in zero/one order. The gated swap exchanges
        // exactly the first and second four lanes, leaving capacity intact.
        for (i, (&(selected, other), bit)) in self.pairs.iter().zip(bits).enumerate() {
            let position = b.constant(F::from_canonical_usize(i));
            let mut block = vec![half, seq, position, bit.target];
            block.extend(selected.elements);
            let opened = b.hash_n_to_hash_no_pad::<H>(block);
            state.set_from_slice(&opened.elements, 0);
            state.set_from_slice(&other.elements, 4);
            state = H::permute_swapped(state, bit, b);
        }
        let mut node = HashOutTarget {
            elements: std::array::from_fn(|i| state.squeeze()[i]),
        };
        let domain = b.constant(F::from_canonical_u32(NODE));
        for (level, (bit, sibling)) in directions.into_iter().zip(self.path).enumerate() {
            let mut input = vec![domain, b.constant(F::from_canonical_usize(level))];
            for (left, right) in [(sibling, node), (node, sibling)] {
                for (a, c) in left.elements.into_iter().zip(right.elements) {
                    input.push(b.select(bit, a, c));
                }
            }
            node = b.hash_n_to_hash_no_pad::<H>(input);
        }
        b.connect_hashes(node, tree);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::suite::{Config, config};

    #[test]
    fn only_the_latest_exact_intent_is_retryable() -> Result<()> {
        let mut signer = Signer::generate()?;
        let root = signer.root();
        let message = [F::ONE; 4].into();
        assert!(signer.authorize(1, message).is_err());
        let first = signer.authorize(0, message)?;
        assert!(signer.unused[0].is_none());
        assert!(signer.authorize(0, Digest::ZERO).is_err());
        assert!(signer.authorize(2, message).is_err());
        let retry = signer.authorize(0, message)?;
        assert!(first.selected.as_slice() == retry.selected.as_slice());
        assert_eq!(first.other, retry.other);
        assert_eq!(first.path, retry.path);

        // A copied signer demonstrates the limit of local sequencing.
        let mut snapshot = signer.snapshot_for_test();
        assert!(snapshot.authorize(0, Digest::ZERO).is_err());
        snapshot.authorize(1, Digest::ZERO)?;
        for seq in 1..EVENTS as u32 {
            signer.authorize(seq, message)?;
            assert!(signer.authorize(seq - 1, message).is_err());
        }
        assert!(signer.unused.iter().all(Option::is_none));
        assert!(signer.authorize(EVENTS as u32, message).is_err());
        assert!(signer.authorize(u32::MAX, message).is_err());
        signer.authorize(EVENTS as u32 - 1, message)?;
        assert_eq!(signer.root(), root);
        assert_eq!(snapshot.root(), root);
        Ok(())
    }

    #[test]
    fn canonical_bits_exclude_aliases_even_when_a_prover_supplies_them() -> Result<()> {
        // Supply adversarial bits directly so the honest split generator
        // cannot mask a missing canonicality constraint.
        let mut b = B::new(config());
        let bits: Vec<_> = (0..64).map(|_| b.add_virtual_bool_target_safe()).collect();
        require_canonical(&mut b, &bits);
        let data = b.build::<Config>();
        let check = |word: u64| -> Result<()> {
            let mut pw = PartialWitness::new();
            for (i, &target) in bits.iter().enumerate() {
                pw.set_bool_target(target, (word >> i) & 1 == 1)?;
            }
            data.verify(data.prove(pw)?)
        };
        for word in [0, 1 << 63, F::ORDER - 2, F::ORDER - 1] {
            check(word)?;
        }
        for word in [F::ORDER, F::ORDER + 1, u64::MAX] {
            assert!(check(word).is_err());
        }
        Ok(())
    }

    #[test]
    fn circuit_checks_both_halves_and_every_event_path() -> Result<()> {
        let mut b = B::new(config());
        let targets = Targets::new(&mut b);
        let index = b.add_virtual_target();
        let digest = b.add_virtual_hash();
        let tree = b.add_virtual_hash();
        targets.constrain(&mut b, index, digest, tree);
        b.register_public_input(index);
        b.register_public_inputs(&digest.elements);
        b.register_public_inputs(&tree.elements);
        let data = b.build::<Config>();
        let check = |seq: u32, message: Digest, root: Digest, sig: &Signature| -> Result<()> {
            let mut pw = PartialWitness::new();
            pw.set_target(index, F::from_canonical_u32(seq))?;
            pw.set_hash_target(digest, message)?;
            pw.set_hash_target(tree, root)?;
            targets.set(&mut pw, sig)?;
            data.verify(data.prove(pw)?)
        };
        let mut signer = Signer::generate()?;
        let root = signer.root();
        let other_root = Signer::generate()?.root();
        let message = Digest {
            elements: [0, 1, 1 << 63, F::ORDER - 1].map(F::from_canonical_u64),
        };
        for seq in 0..EVENTS as u32 {
            let sig = signer.authorize(seq, message)?;
            check(seq, message, root, &sig)?;
        }
        let seq = EVENTS as u32 - 1;
        let sig = signer.authorize(seq, message)?;
        assert!(check(seq, message, other_root, &sig).is_err());
        assert!(check(seq - 1, message, root, &sig).is_err());
        for i in 0..4 {
            let mut changed = message;
            changed.elements[i] += F::ONE;
            assert!(check(seq, changed, root, &sig).is_err());
        }
        assert!(check(seq, message, root, &sig.tampered_for_test()).is_err());
        for level in 0..DEPTH {
            let mut bad = sig.for_retry();
            bad.path[level].elements[0] += F::ONE;
            assert!(check(seq, message, root, &bad).is_err());
        }
        let mut bad = sig.for_retry();
        bad.other[BITS - 1].elements[3] += F::ONE;
        assert!(check(seq, message, root, &bad).is_err());
        let mut short = sig.for_retry();
        short.other.pop();
        assert!(targets.set(&mut PartialWitness::new(), &short).is_err());
        Ok(())
    }
}
