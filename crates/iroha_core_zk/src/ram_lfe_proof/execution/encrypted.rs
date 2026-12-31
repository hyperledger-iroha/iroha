//! Experimental batched proof of the packed affine ciphertext equation.
//! Each round projects both ciphertext components onto one field element
//! per retained prime. Transposing each public broadcast's convolution
//! gives the weights for its 128 strided, centered F257 coefficients.
//! Four consecutive proofs link zero to the projected public output.

use iroha_crypto::{
    HiddenRamFheProgram, RamLfeBgvAffinePlanV1, RamLfeEncryptionKeyCommitmentV1,
    RamLfeEvaluationKeyCommitmentV1, RamLfeInputCiphertextCommitmentV1,
    RamLfeOpeningKeyCommitmentV1, RamLfeOutputCiphertextCommitmentV1, RamLfeProfileIdV1,
};
use iroha_fhe::{
    bgv::{BgvProfile, Ciphertext, EvaluationKeys, PublicKey},
    modular::{add_mod_u64, mul_mod_u64},
};
use rand::{rand_core::TryRng as _, rngs::SysRng};
use rayon::prelude::*;
use zeroize::Zeroizing;

use super::{
    Column, Error, ExecutionContext, ProjectionProof, backend,
    link::{self, Images, Link},
};
use crate::ram_lfe_proof::batch::{Challenges, ROUNDS, WINDOW, run_window, transpose};

const N: usize = 32_768;
const STRIDE: usize = N / 128;
const BLOCKS: usize = 4;

const DOMAIN: &[u8] = b"iroha.ram_lfe.v1.affine_product_batch";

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
/// products in retained prime, round and block order.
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
    roots: Vec<u64>,
    broadcasts: Vec<Vec<u64>>,
    output: Vec<u64>,
}

struct ProductBatch {
    receipt: [u8; 48],
    digest: [u8; 48],
    prime: u64,
    round: usize,
    // Offset first, followed by the 64 input columns in projection order.
    weights: Vec<[u64; 128]>,
    output: u64,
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
            roots: profile.parameters().main_roots[..=self.output.level()].to_vec(),
            broadcasts,
            output,
        })
    }
}

fn column_index(block: usize, slot: usize) -> usize {
    if slot == 16 { 0 } else { 1 + block * 16 + slot }
}

// Prove and check the offset first. A sink stopping after the first proof
// or an invalid initial projection must never advance to the input columns.
fn column_windows() -> impl Iterator<Item = std::ops::Range<usize>> {
    std::iter::once(0..1).chain((1..65).step_by(WINDOW).map(|i| i..(i + WINDOW).min(65)))
}

impl Expansion {
    fn challenges(&self, columns: &[[u8; 48]; 65]) -> Challenges {
        Challenges::new(DOMAIN, &self.receipt, columns)
    }

    fn project(
        &self,
        challenges: &Challenges,
        limb: usize,
        round: usize,
    ) -> Result<ProductBatch, Error> {
        let prime = self.primes[limb];
        let mut weights = vec![[0; 128]; 65];
        let mut output = 0;
        for component in 0..2 {
            let base = (component * self.primes.len() + limb) * N;
            let range = base..base + N;
            let row = challenges.weights(prime, round, component as u8, N)?;
            for (&value, &weight) in self.output[range.clone()].iter().zip(&row) {
                output = add_mod_u64(output, mul_mod_u64(value, weight, prime), prime);
            }
            // The final plaintext addition changes only component zero.
            if component == 0 {
                weights[0] = std::array::from_fn(|i| row[i * STRIDE]);
            }
            for (columns, broadcasts) in weights[1..]
                .chunks_mut(WINDOW)
                .zip(self.broadcasts.chunks(WINDOW))
            {
                columns
                    .par_iter_mut()
                    .zip(broadcasts)
                    .try_for_each(|(column, broadcast)| {
                        let projected =
                            transpose(&broadcast[range.clone()], &row, self.roots[limb], prime)?;
                        for (weight, &v) in column.iter_mut().zip(projected.iter().step_by(STRIDE))
                        {
                            *weight = add_mod_u64(*weight, v, prime);
                        }
                        Ok::<_, Error>(())
                    })?;
            }
        }
        Ok(ProductBatch {
            receipt: self.receipt,
            digest: challenges.digest(),
            prime,
            round,
            weights,
            output,
        })
    }
}

impl ProductBatch {
    fn link(&self, block: usize) -> Link {
        let mut weights = vec![0; 17 * 128];
        for (i, slot) in weights.chunks_exact_mut(128).enumerate() {
            if i != 16 || block + 1 == BLOCKS {
                slot.copy_from_slice(&self.weights[column_index(block, i)]);
            }
        }
        Link {
            prime: self.prime,
            weights,
        }
    }

    fn statement(&self, block: usize, images: &Images) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(22 * 48);
        bytes.extend_from_slice(&self.receipt);
        bytes.extend_from_slice(&self.digest);
        let mut address = [0; 48];
        address[..8].copy_from_slice(&self.prime.to_le_bytes());
        address[8] = self.round as u8;
        address[9] = block as u8;
        bytes.extend_from_slice(&address);
        for image in images {
            bytes.extend_from_slice(image);
        }
        bytes
    }

    fn prove_blocks(&self, columns: &[Column]) -> Result<Vec<ExecutionPart>, Error> {
        let mut previous = Zeroizing::new([0; 40]);
        run_window(
            BLOCKS,
            |block| {
                let link = self.link(block);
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
                let (witness, images, carry) = link.trace(selected, &previous, &salt)?;
                if block + 1 == BLOCKS && images[18] != link::endpoint(self.output) {
                    return Err(Error::Opening);
                }
                previous = carry;
                Ok((link, images, witness))
            },
            |block, (link, images, witness)| {
                let statement = self.statement(block, &images);
                let proof = backend::prove_product(&link, &statement, &images, &witness)
                    .map_err(|_| Error::Construction)?;
                Ok(ExecutionPart::Product {
                    next: images[18],
                    proof,
                })
            },
        )
    }

    fn verify_blocks(
        &self,
        columns: &[[u8; 48]; 65],
        parts: &mut impl Iterator<Item = ExecutionPart>,
    ) -> Result<(), Error> {
        let mut previous = link::endpoint(0);
        run_window(
            BLOCKS,
            |block| {
                let ExecutionPart::Product { next, proof } =
                    parts.next().ok_or(Error::Incomplete)?
                else {
                    return Err(Error::Rejected);
                };
                if proof.len() != link::PROOF_BYTES
                    || (block + 1 == BLOCKS && next != link::endpoint(self.output))
                {
                    return Err(Error::Rejected);
                }
                let images: Images = std::array::from_fn(|i| match i {
                    17 => previous,
                    18 => next,
                    _ => columns[column_index(block, i)],
                });
                previous = next;
                Ok((images, proof))
            },
            |block, (images, proof)| {
                backend::verify_product(
                    &self.link(block),
                    &self.statement(block, &images),
                    &images,
                    &proof,
                )
                .map_err(|_| Error::Rejected)
            },
        )?;
        Ok(())
    }
}

impl ExecutionContext<'_> {
    /// Prove normalization and all dense projections of the ciphertext
    /// equation. The sink must discard partial output on failure.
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
        let mut commitments = [[0; 48]; 65];
        for window in column_windows() {
            let proofs = run_window(
                window.len(),
                |i| Ok((window.start + i) as u8),
                |_, column| self.prove_projection(material.profile, column, key, program),
            )?;
            for (proof, column) in proofs {
                commitments[columns.len()] = proof.output;
                emit(ExecutionPart::Projection(proof))?;
                columns.push(column);
            }
        }
        let challenges = expansion.challenges(&commitments);
        for limb in 0..expansion.primes.len() {
            for round in 0..ROUNDS {
                let batch = expansion.project(&challenges, limb, round)?;
                for part in batch.prove_blocks(&columns)? {
                    emit(part)?;
                }
            }
        }
        Ok(())
    }

    /// Verify every affine column and the experimental batched product checks.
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
        for window in column_windows() {
            let images = run_window(
                window.len(),
                |_| {
                    let ExecutionPart::Projection(proof) = parts.next().ok_or(Error::Incomplete)?
                    else {
                        return Err(Error::Rejected);
                    };
                    if proof.proof.len() != super::PROJECTION_PROOF_BYTES {
                        return Err(Error::Rejected);
                    }
                    Ok(proof)
                },
                |i, proof| {
                    self.verify_projection((window.start + i) as u8, &proof)?;
                    Ok(proof.output)
                },
            )?;
            columns[window].copy_from_slice(&images);
        }
        let expansion = material.expand(self, &plan)?;
        let challenges = expansion.challenges(&columns);
        for limb in 0..expansion.primes.len() {
            for round in 0..ROUNDS {
                let batch = expansion.project(&challenges, limb, round)?;
                batch.verify_blocks(&columns, &mut parts)?;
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
    let key = [0x93; 32];
    let profile = material.profile;
    let (projection, opened) = context.prove_projection(profile, 2, &key, program).unwrap();
    context.verify_projection(2, &projection).unwrap();
    // The fixture gives the offset and this input column equal values.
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

    let challenges = expansion.challenges(&commitments);
    for limb in 0..2 {
        for round in 0..ROUNDS {
            let batch = expansion.project(&challenges, limb, round).unwrap();
            assert_eq!(batch.round, round);
            check_batch(
                &expansion,
                &challenges,
                &batch,
                limb,
                &columns,
                &commitments,
            );
            if limb == 0 && round == 0 {
                check_product_proofs(&expansion, batch, &columns, &commitments);
            }
        }
    }
}

#[cfg(test)]
fn check_product_proofs(
    expansion: &Expansion,
    mut batch: ProductBatch,
    columns: &[Column],
    commitments: &[[u8; 48]; 65],
) {
    use iroha_zkp_vole::quicksilver::Relation;

    let link = batch.link(0);
    assert_eq!(
        (link.witness_bits(), link.constraints()),
        (1_731_448, 1_731_399)
    );
    let parts = batch.prove_blocks(columns).unwrap();
    assert_eq!(parts.len(), BLOCKS);
    let first = || {
        let ExecutionPart::Product { next, proof } = &parts[0] else {
            panic!("expected product")
        };
        ExecutionPart::Product {
            next: *next,
            proof: proof.clone(),
        }
    };
    let mut changed = *commitments;
    changed[2][0] ^= 1;
    assert!(matches!(
        batch.verify_blocks(&changed, &mut std::iter::once(first())),
        Err(Error::Rejected)
    ));

    // Even a column outside this block binds the proof. Keep the exact
    // weights here to exercise the transcript binding in isolation.
    let digest = batch.digest;
    changed = *commitments;
    changed[64][0] ^= 1;
    batch.digest = expansion.challenges(&changed).digest();
    assert_ne!(batch.digest, digest);
    assert!(matches!(
        batch.verify_blocks(&changed, &mut std::iter::once(first())),
        Err(Error::Rejected)
    ));
    batch.digest = digest;

    batch.round = 1;
    assert!(matches!(
        batch.verify_blocks(commitments, &mut std::iter::once(first())),
        Err(Error::Rejected)
    ));
    batch.round = 0;
    assert!(matches!(
        batch.verify_blocks(commitments, &mut std::iter::once(first())),
        Err(Error::Incomplete)
    ));
    let malformed = ExecutionPart::Product {
        next: [0; 48],
        proof: Vec::new(),
    };
    let mut malformed = std::iter::once(malformed).chain(std::iter::from_fn(|| {
        panic!("read after a malformed product")
    }));
    assert!(matches!(
        batch.verify_blocks(commitments, &mut malformed),
        Err(Error::Rejected)
    ));

    // Rebind a private carry and the public endpoint separately. Each part
    // after the changed carry must still use the image from its predecessor.
    for block in [0, BLOCKS - 1] {
        let mut changed = parts.iter().enumerate().map(|(i, part)| {
            let ExecutionPart::Product { next, proof } = part else {
                panic!("expected product")
            };
            let mut next = *next;
            if i == block {
                next[0] ^= 1;
            }
            ExecutionPart::Product {
                next,
                proof: proof.clone(),
            }
        });
        assert!(matches!(
            batch.verify_blocks(commitments, &mut changed),
            Err(Error::Rejected)
        ));
    }
    let ExecutionPart::Product { next, .. } = &parts[BLOCKS - 1] else {
        panic!("expected product")
    };
    assert_eq!(*next, link::endpoint(batch.output));
    let mut parts = parts.into_iter();
    batch.verify_blocks(commitments, &mut parts).unwrap();
    assert!(parts.next().is_none());
}

#[test]
fn ordered_windows_keep_stream_io_on_the_caller_and_report_the_first_error() {
    let windows = column_windows().collect::<Vec<_>>();
    assert_eq!(windows[0], 0..1);
    assert!(windows[1..].iter().all(|window| window.len() == WINDOW));
    assert!(windows.into_iter().flatten().eq(0..65));
    let caller = std::thread::current().id();
    let mut read = 0;
    let output = run_window(
        WINDOW,
        |i| {
            assert_eq!(std::thread::current().id(), caller);
            assert_eq!(i, read);
            read += 1;
            Ok(i + 10)
        },
        |i, input| Ok((i, input)),
    )
    .unwrap();
    assert_eq!(read, WINDOW);
    assert_eq!(output, [(0, 10), (1, 11), (2, 12), (3, 13)]);
    for invalid in [true, false] {
        let result = run_window(
            WINDOW,
            |i| match i {
                0 => Ok(0),
                1 => Err(Error::Incomplete),
                _ => panic!("read past EOF"),
            },
            |_, _| {
                if invalid {
                    Err(Error::Rejected)
                } else {
                    Ok(())
                }
            },
        );
        assert!(matches!(
            (invalid, result),
            (true, Err(Error::Rejected)) | (false, Err(Error::Incomplete))
        ));
    }
    assert!(matches!(
        run_window(
            WINDOW + 1,
            |_| panic!("oversized window"),
            |_, _: ()| Ok(())
        ),
        Err(Error::Layout)
    ));
}

// Cross-check the transposed weights against direct signed convolution at
// the ends of every block and on either side of the packed midpoint. Two
// components of N products of 50-bit residues fit in a signed 128-bit sum.
#[cfg(test)]
fn check_batch(
    expansion: &Expansion,
    challenges: &Challenges,
    batch: &ProductBatch,
    limb: usize,
    columns: &[Column],
    commitments: &[[u8; 48]; 65],
) {
    let prime = expansion.primes[limb];
    let modulus = i128::from(prime);
    assert_eq!(batch.prime, prime);
    let rows = [
        challenges.weights(prime, batch.round, 0, N).unwrap(),
        challenges.weights(prime, batch.round, 1, N).unwrap(),
    ];
    assert_ne!(rows[0], rows[1]);
    assert_eq!(
        batch.weights[0],
        std::array::from_fn(|i| rows[0][i * STRIDE])
    );
    let mut projected_output = 0i128;
    for (component, row) in rows.iter().enumerate() {
        let base = (2 * component + limb) * N;
        for (i, &weight) in row.iter().enumerate() {
            projected_output += i128::from(weight) * i128::from(expansion.output[base + i]);
        }
    }
    assert_eq!(
        projected_output.rem_euclid(modulus),
        i128::from(batch.output)
    );

    let mut total = 0i128;
    let mut carry = Zeroizing::new([0; 40]);
    let mut previous = link::endpoint(0);
    for block in 0..BLOCKS {
        let product = batch.link(block);
        for slot in [0, 15] {
            let broadcast = &expansion.broadcasts[block * 16 + slot];
            for k in [0, 1, 63, 64, 127] {
                let shift = k * STRIDE;
                let mut expected = 0i128;
                for (component, row) in rows.iter().enumerate() {
                    let base = (2 * component + limb) * N;
                    for (i, &weight) in row.iter().enumerate() {
                        let j = (i + N - shift) % N;
                        let value = i128::from(broadcast[base + j]);
                        expected += i128::from(weight) * if i < shift { -value } else { value };
                    }
                }
                assert_eq!(
                    expected.rem_euclid(modulus),
                    i128::from(product.weights[slot * 128 + k])
                );
            }
        }
        let selected = std::array::from_fn(|i| &columns[column_index(block, i)]);
        for (slot, column) in selected.iter().enumerate() {
            for (i, bytes) in column[32..].chunks_exact(2).enumerate() {
                total += centered(bytes) * i128::from(product.weights[slot * 128 + i]);
            }
        }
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
        assert_eq!(
            u64::from_le_bytes(next[32..].try_into().unwrap()),
            total.rem_euclid(modulus) as u64
        );
        previous = images[18];
        carry = next;
    }
    assert_eq!(previous, link::endpoint(batch.output));
}

#[cfg(test)]
fn centered(bytes: &[u8]) -> i128 {
    let scalar = i128::from(u16::from_le_bytes([bytes[0], bytes[1]]));
    assert!(scalar <= 256);
    if scalar > 128 { scalar - 257 } else { scalar }
}

// Reconstruct all ciphertext words without using any challenge, transpose
// or proof arithmetic. Each packed monomial shifts an entire broadcast,
// negating the part wrapped by X^N = -1.
#[cfg(test)]
fn check_all_words(expansion: &Expansion, columns: &[Column]) {
    assert_eq!(expansion.output.len(), 131_072);
    for (limb, expected) in expansion.output.chunks_exact(N).enumerate() {
        let prime = i128::from(expansion.primes[limb % 2]);
        let mut sums = vec![0i128; N];
        if limb < 2 {
            for (k, bytes) in columns[0][32..].chunks_exact(2).enumerate() {
                sums[k * STRIDE] = centered(bytes);
            }
        }
        let mut nonzero = [false; BLOCKS];
        for (index, column) in columns[1..].iter().enumerate() {
            let broadcast = &expansion.broadcasts[index][limb * N..][..N];
            for (k, bytes) in column[32..].chunks_exact(2).enumerate() {
                let scalar = centered(bytes);
                if scalar == 0 {
                    continue;
                }
                nonzero[index / 16] = true;
                let (wrapped, direct) = sums.split_at_mut(k * STRIDE);
                let (positive, negative) = broadcast.split_at(direct.len());
                for (dst, &v) in direct.iter_mut().zip(positive) {
                    *dst += scalar * i128::from(v);
                }
                for (dst, &v) in wrapped.iter_mut().zip(negative) {
                    *dst -= scalar * i128::from(v);
                }
            }
        }
        assert_eq!(nonzero, [true; BLOCKS]);
        for (i, &word) in expected.iter().enumerate() {
            assert_eq!(
                sums[i].rem_euclid(prime),
                i128::from(word),
                "word {}",
                limb * N + i
            );
        }
    }
}
