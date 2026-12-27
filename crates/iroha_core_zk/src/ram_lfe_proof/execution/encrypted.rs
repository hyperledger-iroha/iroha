//! Proof of the packed affine ciphertext equation. The 64 broadcasts depend
//! only on the public input and evaluation keys. Each private multiplication
//! is a negacyclic convolution with 128 strided centered F257 coefficients.
//! Four consecutive proofs bind one output word from zero to its public value.

use iroha_crypto::{
    HiddenRamFheProgram, RamLfeBgvAffinePlanV1, RamLfeEncryptionKeyCommitmentV1,
    RamLfeEvaluationKeyCommitmentV1, RamLfeInputCiphertextCommitmentV1,
    RamLfeOpeningKeyCommitmentV1, RamLfeOutputCiphertextCommitmentV1, RamLfeProfileIdV1,
};
use iroha_fhe::bgv::{BgvProfile, Ciphertext, EvaluationKeys, PublicKey};
use rand::{rand_core::TryRng as _, rngs::SysRng};
use zeroize::Zeroizing;

use super::{
    Column, Error, ExecutionContext, ProjectionProof, backend,
    link::{self, Carry, Images, Link},
};

const N: usize = 32_768;
const STRIDE: usize = N / 128;
const BLOCKS: usize = 4;

/// Public material supplied independently of proof bytes. The verifier
/// reconstructs the active plan and every public broadcast itself.
#[derive(Clone, Copy)]
pub struct ExecutionMaterial<'a> {
    /// Canonical affine BGV ring.
    pub profile: &'a BgvProfile,
    /// Client encryption key.
    pub public: &'a PublicKey,
    /// Registered switching material.
    pub keys: &'a EvaluationKeys,
    /// Original fresh client ciphertext.
    pub input: &'a Ciphertext,
    /// Claimed output ciphertext.
    pub output: &'a Ciphertext,
}

/// One element of a complete proof stream. All 65 projections precede the
/// products in native component, limb, coefficient and block order.
pub enum ExecutionPart {
    /// Opening of one committed affine column against the same hidden tape.
    Projection(ProjectionProof),
    /// Proof of one update to the hidden running sum.
    Product {
        /// Commitment to the next residue, or the public terminal image.
        next: [u8; 48],
        /// Proof under the encrypted-product transcript.
        proof: Vec<u8>,
    },
}

struct Expansion {
    receipt: [u8; 48],
    primes: Vec<u64>,
    broadcasts: Vec<Vec<u64>>,
    output: Vec<u64>,
}

impl ExecutionMaterial<'_> {
    fn checked_plan(&self, context: &ExecutionContext<'_>) -> Result<RamLfeBgvAffinePlanV1, Error> {
        let policy = context.policy;
        let profile = self.profile;
        let plan = RamLfeBgvAffinePlanV1::for_proof(profile).map_err(|_| Error::Policy)?;
        if profile.degree() != N
            || self.output.level() != 1
            || self.output.shape() != *plan.output_shape()
            || policy.profile
                != RamLfeProfileIdV1::from_descriptor(&profile.parameters().canonical_bytes())?
            || self.input.shape()
                != profile
                    .plan_fresh(profile.master_plaintext())
                    .map_err(|_| Error::Layout)?
        {
            return Err(Error::Policy);
        }
        let public = self.public.to_bytes(profile).map_err(|_| Error::Policy)?;
        if policy.encryption_key != RamLfeEncryptionKeyCommitmentV1::commit(&public)?
            || policy.opening_key != RamLfeOpeningKeyCommitmentV1::commit(&public)?
            || context.receipt.input_ciphertext
                != RamLfeInputCiphertextCommitmentV1::commit(
                    &self.input.to_bytes(profile).map_err(|_| Error::Policy)?,
                )?
            || context.receipt.output_ciphertext
                != RamLfeOutputCiphertextCommitmentV1::commit(
                    &self.output.to_bytes(profile).map_err(|_| Error::Policy)?,
                )?
            || policy.evaluation_key
                != RamLfeEvaluationKeyCommitmentV1::commit(
                    &self.keys.to_bytes(profile).map_err(|_| Error::Policy)?,
                )?
        {
            return Err(Error::Policy);
        }
        Ok(plan)
    }

    fn expand(
        &self,
        context: &ExecutionContext<'_>,
        plan: &RamLfeBgvAffinePlanV1,
    ) -> Result<Expansion, Error> {
        let profile = self.profile;
        let primes = profile.parameters().main_primes[..=self.output.level()].to_vec();
        let output = self.output.canonical_words();
        if output.len() != 2 * N * primes.len() {
            return Err(Error::Layout);
        }
        let batch = plan
            .proof_broadcasts(profile, self.input, self.keys)
            .map_err(|_| Error::Policy)?;
        if batch.len() != BLOCKS * 16 {
            return Err(Error::Layout);
        }
        let mut broadcasts = Vec::with_capacity(batch.len());
        for selected in batch {
            let selected = selected.map_err(|_| Error::Policy)?;
            let words = selected.canonical_words();
            if selected.level() != self.output.level() || words.len() != output.len() {
                return Err(Error::Layout);
            }
            broadcasts.push(words);
        }
        Ok(Expansion {
            receipt: *context.receipt.commitment()?.as_hash(),
            primes,
            broadcasts,
            output,
        })
    }
}

fn column_index(block: usize, slot: usize) -> usize {
    if slot == 16 { 0 } else { 1 + block * 16 + slot }
}

impl Expansion {
    fn link(&self, word: usize, block: usize) -> Link {
        let prime = self.primes[(word / N) % self.primes.len()];
        let index = word % N;
        let base = word - index;
        let mut weights = vec![0; 17 * 128];
        for (column, broadcast) in self.broadcasts[block * 16..][..16].iter().enumerate() {
            for k in 0..128 {
                let shift = k * STRIDE;
                let value = broadcast[base + (index + N - shift) % N];
                weights[column * 128 + k] = if shift > index && value != 0 {
                    prime - value
                } else {
                    value
                };
            }
        }
        // The final plaintext addition changes only component zero.
        if block + 1 == BLOCKS && word < N * self.primes.len() && index.is_multiple_of(STRIDE) {
            weights[16 * 128 + index / STRIDE] = 1;
        }
        Link { prime, weights }
    }

    fn statement(&self, word: usize, block: usize, images: &Images) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(21 * 48);
        bytes.extend_from_slice(&self.receipt);
        let mut address = [0; 48];
        address[..8].copy_from_slice(&(word as u64).to_le_bytes());
        address[8] = block as u8;
        bytes.extend_from_slice(&address);
        for image in images {
            bytes.extend_from_slice(image);
        }
        bytes
    }

    fn prove_block(
        &self,
        word: usize,
        block: usize,
        columns: &[Column],
        previous: &Carry,
    ) -> Result<(ExecutionPart, Carry), Error> {
        let link = self.link(word, block);
        let mut salt = Zeroizing::new([0; 32]);
        if block + 1 != BLOCKS {
            SysRng
                .try_fill_bytes(&mut salt[..])
                .map_err(|_| Error::Construction)?;
            if *salt == [0; 32] {
                return Err(Error::Construction);
            }
        }
        let selected = std::array::from_fn(|i| &columns[column_index(block, i)]);
        let (witness, images, carry) = link.trace(selected, previous, &salt)?;
        if block + 1 == BLOCKS && images[18] != link::endpoint(self.output[word]) {
            return Err(Error::Opening);
        }
        let statement = self.statement(word, block, &images);
        let proof = backend::prove_product(&link, &statement, &images, &witness)
            .map_err(|_| Error::Construction)?;
        Ok((
            ExecutionPart::Product {
                next: images[18],
                proof,
            },
            carry,
        ))
    }

    fn verify_block(
        &self,
        word: usize,
        block: usize,
        columns: &[[u8; 48]; 65],
        previous: [u8; 48],
        part: ExecutionPart,
    ) -> Result<[u8; 48], Error> {
        let ExecutionPart::Product { next, proof } = part else {
            return Err(Error::Rejected);
        };
        if proof.len() != link::PROOF_BYTES
            || (block + 1 == BLOCKS && next != link::endpoint(self.output[word]))
        {
            return Err(Error::Rejected);
        }
        let images = std::array::from_fn(|i| match i {
            17 => previous,
            18 => next,
            _ => columns[column_index(block, i)],
        });
        backend::verify_product(
            &self.link(word, block),
            &self.statement(word, block, &images),
            &images,
            &proof,
        )
        .map_err(|_| Error::Rejected)?;
        Ok(next)
    }
}

impl ExecutionContext<'_> {
    /// Prove normalization and each encrypted output word in order. The sink
    /// must discard partial output on failure. The proof volume is currently
    /// too large for network submission even when streamed.
    ///
    /// # Errors
    /// Rejects unrelated material, incorrect computation and delivery failures.
    pub fn prove_execution(
        &self,
        material: ExecutionMaterial<'_>,
        key: &[u8; 32],
        program: &HiddenRamFheProgram,
        mut emit: impl FnMut(ExecutionPart) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.check(0)?;
        self.policy.function.verify_opening(
            &iroha_crypto::RamLfeProgramKeyV1::from_bytes(*key)?,
            program,
        )?;
        let plan = material.checked_plan(self)?;
        let expansion = material.expand(self, &plan)?;
        let mut columns = Vec::with_capacity(65);
        for i in 0..=64 {
            let (proof, column) = self.prove_projection(material.profile, i, key, program)?;
            emit(ExecutionPart::Projection(proof))?;
            columns.push(column);
        }
        for word in 0..expansion.output.len() {
            let mut carry = Zeroizing::new([0; 40]);
            for block in 0..BLOCKS {
                let (part, next) = expansion.prove_block(word, block, &columns, &carry)?;
                emit(part)?;
                carry = next;
            }
        }
        Ok(())
    }

    /// Verify every affine column and its use in the exact ciphertext equation.
    /// This does not prove input/key provenance, sanitizer use or decryption.
    ///
    /// # Errors
    /// Rejects unrelated inputs and missing, malformed, repeated or extra parts.
    pub fn verify_execution(
        &self,
        material: ExecutionMaterial<'_>,
        parts: impl IntoIterator<Item = ExecutionPart>,
    ) -> Result<(), Error> {
        self.check(0)?;
        // Bind the public material before consuming the stream. Defer the
        // broadcasts until all projection proofs have passed.
        let plan = material.checked_plan(self)?;
        let mut parts = parts.into_iter();
        let mut columns = [[0; 48]; 65];
        for (i, column) in columns.iter_mut().enumerate() {
            let ExecutionPart::Projection(proof) = parts.next().ok_or(Error::Incomplete)? else {
                return Err(Error::Rejected);
            };
            self.verify_projection(i as u8, &proof)?;
            *column = proof.output;
        }
        let expansion = material.expand(self, &plan)?;
        for word in 0..expansion.output.len() {
            let mut previous = link::endpoint(0);
            for block in 0..BLOCKS {
                previous = expansion.verify_block(
                    word,
                    block,
                    &columns,
                    previous,
                    parts.next().ok_or(Error::Incomplete)?,
                )?;
            }
        }
        if parts.next().is_some() {
            return Err(Error::Rejected);
        }
        Ok(())
    }
}

#[cfg(test)]
pub(in crate::ram_lfe_proof) fn check_real_execution(
    context: &ExecutionContext<'_>,
    material: ExecutionMaterial<'_>,
    program: &HiddenRamFheProgram,
) {
    use iroha_crypto::{RamLfeInitialMemoryV1, RamLfeProgramKeyV1};
    use iroha_zkp_vole::quicksilver::Relation;
    let key = [0x93; 32];
    let profile = material.profile;
    let (projection, opened) = context.prove_projection(profile, 2, &key, program).unwrap();
    context.verify_projection(2, &projection).unwrap();
    // Both columns happen to have the same value, but different semantics.
    assert!(context.verify_projection(0, &projection).is_err());
    assert!(context.verify_projection(65, &projection).is_err());
    assert!(
        context
            .prove_execution(material, &[0x91; 32], program, |_| panic!(
                "wrong program key"
            ))
            .is_err()
    );
    assert!(matches!(
        context.verify_execution(material, []),
        Err(Error::Incomplete)
    ));
    let owner = RamLfeProgramKeyV1::from_bytes(key).unwrap();
    let lanes = RamLfeInitialMemoryV1::derive(
        &owner,
        context.policy.function.id().unwrap(),
        context.receipt.associated_data,
    )
    .unwrap();
    let mut columns = (0..=64)
        .map(|i| {
            let values = super::project(program, i, &lanes).unwrap();
            super::pack_column(profile, &[i + 1; 32], &values).unwrap()
        })
        .collect::<Vec<_>>();
    columns[2] = opened;
    let commitments = std::array::from_fn(|i| super::commitment(&columns[i]));
    assert_eq!(commitments[2], projection.output);
    drop(projection);

    let wrong = ExecutionMaterial {
        output: material.input,
        ..material
    };
    let unread = std::iter::from_fn(|| panic!("read a proof before checking material"));
    assert!(matches!(
        context.verify_execution(wrong, unread),
        Err(Error::Policy)
    ));
    let plan = material.checked_plan(context).unwrap();
    let expansion = material.expand(context, &plan).unwrap();
    assert_eq!(expansion.primes.len(), 2);
    check_all_words(&expansion, &columns);
    let link = expansion.link(0, 0);
    assert_eq!(
        (link.witness_bits(), link.constraints()),
        (2_831_232, 2_831_183)
    );
    let initial = Zeroizing::new([0; 40]);
    let (part, mut carry) = expansion.prove_block(0, 0, &columns, &initial).unwrap();
    let ExecutionPart::Product { next, proof } = part else {
        panic!("expected product")
    };
    let mut changed = commitments;
    changed[2][0] ^= 1;
    let make_part = || ExecutionPart::Product {
        next,
        proof: proof.clone(),
    };
    assert!(
        expansion
            .verify_block(0, 0, &changed, link::endpoint(0), make_part())
            .is_err()
    );
    assert!(
        expansion
            .verify_block(1, 0, &commitments, link::endpoint(0), make_part())
            .is_err()
    );
    assert_eq!(
        expansion
            .verify_block(
                0,
                0,
                &commitments,
                link::endpoint(0),
                ExecutionPart::Product { next, proof }
            )
            .unwrap(),
        next
    );

    // Prove every block of the first word, including the final public
    // endpoint. Each block contains a nonzero input column in this fixture.
    let mut previous = next;
    for block in 1..BLOCKS {
        let (part, updated) = expansion.prove_block(0, block, &columns, &carry).unwrap();
        previous = expansion
            .verify_block(0, block, &commitments, previous, part)
            .unwrap();
        carry = updated;
    }
    assert_eq!(previous, link::endpoint(expansion.output[0]));

    // Reconstruct real ciphertext words on both sides of a stride boundary,
    // both components, and both moduli. The last block adds the offset.
    for word in [0, STRIDE - 1, N + STRIDE, 2 * N + 1, 4 * N - 1] {
        let mut carry = Zeroizing::new([0; 40]);
        let mut previous = link::endpoint(0);
        for block in 0..BLOCKS {
            let product = expansion.link(word, block);
            let selected = std::array::from_fn(|i| &columns[column_index(block, i)]);
            let salt = if block + 1 == BLOCKS {
                [0; 32]
            } else {
                [0x31 + block as u8; 32]
            };
            let (_, images, next) = product.trace(selected, &carry, &salt).unwrap();
            for i in 0..17 {
                assert_eq!(images[i], commitments[column_index(block, i)]);
            }
            assert_eq!(images[17], previous);
            previous = images[18];
            carry = next;
        }
        assert_eq!(
            previous,
            link::endpoint(expansion.output[word]),
            "word {word}"
        );
    }
}

// Independently evaluate the verifier's public rows as signed integer
// products against the packed columns, including every wraparound, limb,
// component and offset position. This checks arithmetic, not proof bytes.
#[cfg(test)]
fn check_all_words(expansion: &Expansion, columns: &[Column]) {
    let mut terms = Vec::new();
    for block in 0..BLOCKS {
        let mut nonzero = Vec::new();
        for slot in 0..17 {
            let column = &columns[column_index(block, slot)];
            for (k, bytes) in column[32..].chunks_exact(2).enumerate() {
                let scalar = i128::from(u16::from_le_bytes([bytes[0], bytes[1]]));
                assert!(scalar <= 256);
                if scalar != 0 {
                    let lift = if scalar > 128 { scalar - 257 } else { scalar };
                    nonzero.push((slot * 128 + k, lift));
                }
            }
        }
        assert!(nonzero.iter().any(|&(position, _)| position < 16 * 128));
        terms.push(nonzero);
    }
    assert_eq!(expansion.output.len(), 131_072);
    for (word, &expected) in expansion.output.iter().enumerate() {
        let prime = expansion.primes[(word / N) % 2];
        let mut sum = 0i128;
        for (block, inputs) in terms.iter().enumerate() {
            let link = expansion.link(word, block);
            assert_eq!(link.prime, prime);
            for &(position, lift) in inputs {
                sum += lift * i128::from(link.weights[position]);
            }
        }
        assert_eq!(
            sum.rem_euclid(i128::from(prime)),
            i128::from(expected),
            "word {word}"
        );
    }
}
