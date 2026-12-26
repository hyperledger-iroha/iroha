//! A private opening for both ordered sets of ten transcript evaluations.
//! The child proves this opening inside its monetary relation. The mask
//! hash depends only on independent secret words. The seed is public.
//! TODO: prove joint privacy of the entire proof and quantum composition.
//! This commitment alone only hides its own message.
use super::*;
use crate::B;
use plonky2::iop::{target::Target, witness::WitnessWrite};
use zeroize::{Zeroize, Zeroizing};

const SECRET: usize = 16;
const SEED: usize = SECRET + 3;
pub(in crate::recursive) const WORDS: usize = SEED + 8;
pub(in crate::recursive) type Record<T> = [T; 48];

// Both points share the same product root.
pub(super) fn record<T: Copy>(
    context: [[T; 4]; 6],
    points: [[T; 2]; 2],
    targets: [[T; 2]; 10],
) -> Record<T> {
    let mut result = [context[0][0]; 48];
    result[..24].copy_from_slice(context.as_flattened());
    result[24..28].copy_from_slice(points.as_flattened());
    result[28..].copy_from_slice(targets.as_flattened());
    result
}

// Both fixed lengths are multiples of the sponge rate.
fn prefix(mask: bool) -> [F; 8] {
    [
        0x4b505131,
        0x50414952,
        if mask { 1 } else { 2 },
        16,
        19,
        48,
        2,
        10,
    ]
    .map(F::from_canonical_u32)
}

fn sample<const N: usize>() -> Result<[F; N]> {
    let mut raw = Zeroizing::new([[0u8; 8]; N]);
    let entropy = || anyhow::anyhow!("joint commitment entropy unavailable");
    getrandom::fill(raw.as_flattened_mut()).map_err(|_| entropy())?;
    for bytes in raw.iter_mut() {
        while u64::from_le_bytes(*bytes) >= F::ORDER {
            getrandom::fill(bytes).map_err(|_| entropy())?;
        }
    }
    Ok(std::array::from_fn(|i| {
        F::from_canonical_u64(u64::from_le_bytes(raw[i]))
    }))
}

fn commit(parents: &[Record<F>; 2], seed: &[F; SEED], secret: &[F; SECRET]) -> [F; WORDS] {
    let mut input = [F::ZERO; 8 + SECRET];
    input[..8].copy_from_slice(&prefix(true));
    input[8..].copy_from_slice(secret);
    let mask_hash = H::hash_no_pad(&input);
    for x in &mut input[8..] {
        x.0.zeroize();
    }
    let mut msg = [F::ZERO; 104];
    msg[..8].copy_from_slice(&prefix(false));
    msg[8..].copy_from_slice(parents.as_flattened());
    let digest = H::hash_no_pad(&msg);
    let mut out = [F::ZERO; WORDS];
    out[..SEED].copy_from_slice(seed);
    out[SEED..SEED + 4].copy_from_slice(&mask_hash.elements);
    for i in 0..4 {
        // Four windows, each shifted one word to the left.
        out[SEED + 4 + i] = digest.elements[i]
            + seed[3 - i..][..SECRET]
                .iter()
                .zip(secret)
                .map(|(&s, &r)| s * r)
                .sum::<F>();
    }
    out
}

pub(in crate::recursive) struct Seal {
    secret: [Target; SECRET],
    public: [Target; WORDS],
}

impl Seal {
    pub(in crate::recursive) fn constrain(b: &mut B, parents: [Record<Target>; 2]) -> Self {
        let secret = b.add_virtual_target_arr::<SECRET>();
        let seed = b.add_virtual_target_arr::<SEED>();
        let mut r = b.constants(&prefix(true));
        r.extend(secret);
        let mask_hash = b.hash_n_to_hash_no_pad::<H>(r);
        let mut words = b.constants(&prefix(false));
        words.extend_from_slice(parents.as_flattened());
        let digest = b.hash_n_to_hash_no_pad::<H>(words);
        let mut public = [seed[0]; WORDS];
        public[..SEED].copy_from_slice(&seed);
        public[SEED..SEED + 4].copy_from_slice(&mask_hash.elements);
        for (i, &word) in digest.elements.iter().enumerate() {
            public[SEED + 4 + i] = secret
                .iter()
                .enumerate()
                .fold(word, |acc, (j, &r)| b.mul_add(seed[3 + j - i], r, acc));
        }
        b.register_public_inputs(&public);
        Self { secret, public }
    }

    pub(in crate::recursive) fn set(
        &self,
        pw: &mut PartialWitness<F>,
        parents: &[Record<F>; 2],
    ) -> Result<()> {
        let mut secret = sample()?;
        let result = (|| {
            let seed = sample()?;
            let public = commit(parents, &seed, &secret);
            pw.set_target_arr(&self.secret, &secret)?;
            pw.set_target_arr(&self.public, &public)?;
            Ok(())
        })();
        for x in &mut secret {
            x.0.zeroize();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::iop::witness::Witness;

    fn parents() -> [Record<F>; 2] {
        std::array::from_fn(|side| {
            let word = |i| F::from_canonical_usize(side * 48 + i + 1);
            record(
                std::array::from_fn(|i| std::array::from_fn(|j| word(4 * i + j))),
                std::array::from_fn(|i| std::array::from_fn(|j| word(24 + 2 * i + j))),
                std::array::from_fn(|i| std::array::from_fn(|j| word(28 + 2 * i + j))),
            )
        })
    }

    #[test]
    fn layout_and_each_toeplitz_diagonal() {
        let x = parents();
        for (i, word) in x.as_flattened().iter().enumerate() {
            assert_eq!(*word, F::from_canonical_usize(i + 1));
        }
        let seed = std::array::from_fn(|i| F::from_canonical_usize(i + 1));
        let base = commit(&x, &seed, &[F::ZERO; SECRET]);
        for j in 0..SECRET {
            let mut r = [F::ZERO; SECRET];
            r[j] = F::ONE;
            let c = commit(&x, &seed, &r);
            assert_eq!(c[..SEED], seed);
            for i in 0..4 {
                assert_eq!(
                    c[SEED + 4 + i] - base[SEED + 4 + i],
                    F::from_canonical_usize(4 + j - i)
                );
            }
        }
        assert_ne!(prefix(true), prefix(false));
    }

    #[test]
    fn every_parent_word_is_constrained_and_the_seed_is_public() -> Result<()> {
        let mut b = B::new(crate::suite::config());
        let slots = std::array::from_fn(|_| b.add_virtual_target_arr::<48>());
        let seal = Seal::constrain(&mut b, slots);
        let data = b.build_with_options::<Config>(false);
        assert_eq!(data.prover_only.public_inputs, seal.public);
        let x = parents();
        let mut pw = PartialWitness::new();
        seal.set(&mut pw, &x)?;
        let check = |mut assignment: PartialWitness<F>, input: &[Record<F>; 2]| -> Result<()> {
            assignment.set_target_arr(slots.as_flattened(), input.as_flattened())?;
            generate_partial_witness(assignment, &data.prover_only, &data.common)?;
            Ok(())
        };
        check(pw.clone(), &x)?;
        for i in 0..96 {
            let mut changed = x;
            changed.as_flattened_mut()[i] += F::ONE;
            assert!(check(pw.clone(), &changed).is_err());
        }
        assert!(check(pw.clone(), &[x[1], x[0]]).is_err());
        for t in seal.secret.into_iter().chain(seal.public) {
            let mut changed = pw.clone();
            let v = changed.target_values.get_mut(&t).unwrap();
            *v += F::ONE;
            assert!(check(changed, &x).is_err());
        }
        let mut next = PartialWitness::new();
        seal.set(&mut next, &x)?;
        assert_ne!(next.get_targets(&seal.secret), pw.get_targets(&seal.secret));
        assert_ne!(next.get_targets(&seal.public), pw.get_targets(&seal.public));
        check(next, &x)
    }
}
