//! Private, unqualified VOLE backend for the experimental RAM-LFE relations.
//!
//! Each caller supplies the canonical statement covering every public input.
//! The purpose fixes the namespace of every oracle in extended FAEST-256s.
//! These gates enforce encoding and resource bounds only. TODO(R.8): qualify
//! each real relation at its actual dimensions, which exceed the published
//! universal-hash lemma ranges, before considering any use for admission.

use iroha_zkp_vole::{
    codec,
    field::Gf256,
    hash::{Hasher, Namespace, Oracle},
    params::{FAEST_256S, IV_BYTES, ProofParams, SecurityLevel},
    proof::{self, ProofContext, ProofError},
    quicksilver::Relation,
    randomness::Tape,
    variant::{Construction, SALT_BYTES},
};
use rand::{rand_core::TryRng as _, rngs::SysRng};
use zeroize::{Zeroize, ZeroizeOnDrop};

const LEVEL: SecurityLevel = SecurityLevel::L256;
/// The caller reserves this many zero bytes before the first relation secret.
pub(super) const PAD_BYTES: usize = LEVEL.bytes();

const DERIVATION_DOMAIN: &[u8] =
    b"iroha.ram_lfe.v1.identifier_derivation.vole.faest_256s.extended\0";
const DECRYPTION_DOMAIN: &[u8] =
    b"iroha.ram_lfe.v1.affine_decryption_batch.vole.faest_256s.extended\0";
const INPUT_DOMAIN: &[u8] = b"iroha.ram_lfe.v1.affine_input_batch.vole.faest_256s.extended\0";
const PRODUCT_DOMAIN: &[u8] = b"iroha.ram_lfe.v1.affine_product_batch.vole.faest_256s.extended\0";
const EXECUTION_DOMAIN: &[u8] = b"iroha.ram_lfe.v1.affine_execution.vole.faest_256s.extended\0";

// Thirteen permutations with 12 full 1,600-bit checkpoints each, scalar
// interpolation, private inputs, pad and nonzero checks. Emitted counts exclude Booleanity.
const DERIVATION_WITNESS_BITS: usize = 357_872;
const DERIVATION_EMITTED: usize = 358_450;
const DERIVATION_PROOF_BYTES: usize = 995_086;

/// Failures do not expose witness material or the index of a failed constraint.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(super) enum Error {
    #[error("invalid RAM-LFE proof dimensions or statement length")]
    Bounds,
    #[error("invalid RAM-LFE proof witness")]
    Witness,
    #[error("RAM-LFE proof entropy unavailable")]
    Entropy,
    #[error("RAM-LFE proof construction failed")]
    Backend,
    #[error("RAM-LFE proof rejected")]
    Rejected,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Input,
    Derivation,
    Execution,
    Decryption,
    Product,
}

/// Exact resource usage of one part of the fixed affine claim schedule.
/// The codec permits larger relations than the published hash lemmas cover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProofWorkload {
    /// Name of this relation within the claim.
    pub relation: &'static str,
    /// Number of proofs required, with no sampling or early success.
    pub repetitions: u64,
    /// Public statement length in bytes per proof.
    pub statement_bytes: usize,
    /// Witness, constraint and hash lengths including Booleanity.
    pub params: ProofParams,
    /// Exact size of one proof, excluding external commitments and framing.
    pub proof_bytes: usize,
}

impl Purpose {
    fn workload(self) -> Result<ProofWorkload, Error> {
        use super::{execution, input};
        let (relation, repetitions, fields, bits, emitted, expected) = match self {
            Self::Input => (
                "input",
                input::BLOCKS as u64,
                6,
                input::WITNESS_BITS,
                input::EMITTED,
                input::PROOF_BYTES,
            ),
            Self::Execution => (
                "projection",
                65,
                6,
                execution::PROJECTION_WITNESS_BITS,
                execution::PROJECTION_EMITTED,
                execution::PROJECTION_PROOF_BYTES,
            ),
            Self::Product => (
                "product",
                2 * super::batch::ROUNDS as u64 * 4,
                22,
                1_809_784,
                1_809_735,
                execution::PRODUCT_PROOF_BYTES,
            ),
            Self::Decryption => (
                "decryption",
                super::decryption::BLOCKS as u64,
                6,
                super::decryption::WITNESS_BITS,
                super::decryption::EMITTED,
                super::decryption::BLOCK_PROOF_BYTES,
            ),
            Self::Derivation => (
                "derivation",
                1,
                6,
                DERIVATION_WITNESS_BITS,
                DERIVATION_EMITTED,
                DERIVATION_PROOF_BYTES,
            ),
        };
        let params = ProofParams::new(*FAEST_256S.vole(), bits, bits + emitted)
            .map_err(|_| Error::Bounds)?;
        let proof_bytes = codec::proof_bytes_as(Construction::Extended, &params);
        if proof_bytes != expected {
            return Err(Error::Bounds);
        }
        Ok(ProofWorkload {
            relation,
            repetitions,
            statement_bytes: fields * 48,
            params,
            proof_bytes,
        })
    }

    fn domain(self) -> &'static [u8] {
        match self {
            Self::Input => INPUT_DOMAIN,
            Self::Execution => EXECUTION_DOMAIN,
            Self::Product => PRODUCT_DOMAIN,
            Self::Decryption => DECRYPTION_DOMAIN,
            Self::Derivation => DERIVATION_DOMAIN,
        }
    }
}

/// Return the five workloads grouped by relation for a complete claim. Inspect each row's
/// `params.within_proven_hash_bounds()` separately from its encoding cost.
/// Successful construction alone does not qualify a backend for admission.
///
/// # Errors
/// Rejects a parameter or encoding change inconsistent with the circuit.
pub fn proof_workload() -> Result<[ProofWorkload; 5], super::Error> {
    let row = |purpose: Purpose| purpose.workload().map_err(|_| super::Error::Layout);
    Ok([
        row(Purpose::Input)?,
        row(Purpose::Execution)?,
        row(Purpose::Product)?,
        row(Purpose::Decryption)?,
        row(Purpose::Derivation)?,
    ])
}

struct Instance {
    context: ProofContext<'static>,
    mu: [u8; 2 * LEVEL.bytes()],
    witness_bytes: usize,
    proof_bytes: usize,
}

fn prepare<R: Relation<Gf256>>(
    purpose: Purpose,
    relation: &R,
    statement: &[u8],
) -> Result<Instance, Error> {
    let shape = purpose.workload()?;
    if statement.len() != shape.statement_bytes
        || relation.witness_bits() != shape.params.witness_bits()
        || relation.constraints() != shape.params.constraints() - shape.params.witness_bits()
    {
        return Err(Error::Bounds);
    }
    let instance = transcript(purpose, relation, statement)?;
    if instance.proof_bytes != shape.proof_bytes {
        return Err(Error::Bounds);
    }
    Ok(instance)
}

fn transcript<R: Relation<Gf256>>(
    purpose: Purpose,
    relation: &R,
    statement: &[u8],
) -> Result<Instance, Error> {
    let domain = purpose.domain();
    let namespace = Namespace::new(domain).map_err(|_| Error::Backend)?;
    let context =
        ProofContext::extended(namespace, *FAEST_256S.vole()).map_err(|_| Error::Backend)?;
    let params = context
        .params_for::<Gf256, R>(relation)
        .map_err(|_| Error::Bounds)?;
    let proof_bytes = codec::proof_bytes_as(context.construction(), &params);
    // H2Mu binds ell, C (including Booleanity) and the exact statement byte
    // length as little-endian u64s, followed by the complete statement.
    let mut hasher = Hasher::new_in(namespace, LEVEL, Oracle::H2Mu);
    hasher.update(&(params.witness_bits() as u64).to_le_bytes());
    hasher.update(&(params.constraints() as u64).to_le_bytes());
    hasher.update(&(statement.len() as u64).to_le_bytes());
    hasher.update(statement);
    let mut mu = [0; 2 * LEVEL.bytes()];
    hasher.finalize(&mut mu).map_err(|_| Error::Backend)?;
    Ok(Instance {
        proof_bytes,
        witness_bytes: params.witness_bytes(),
        context,
        mu,
    })
}

// Keep the borrowed caller witness untouched. Erase the exact private copy
// and all four entropy destinations even on a partial fill or an unwind.
struct ProverBuffers {
    padded: Box<[u8]>,
    root: [u8; LEVEL.bytes()],
    iv_pre: [u8; IV_BYTES],
    salt: [u8; SALT_BYTES],
}

impl Drop for ProverBuffers {
    fn drop(&mut self) {
        self.padded.zeroize();
        self.root.zeroize();
        self.iv_pre.zeroize();
        self.salt.zeroize();
        #[cfg(test)]
        if self.padded.iter().all(|&b| b == 0)
            && self.root == [0; LEVEL.bytes()]
            && self.iv_pre == [0; IV_BYTES]
            && self.salt == [0; SALT_BYTES]
        {
            tests::CLEARED_BYTES.with(|n| {
                n.set(n.get() + self.padded.len() + self.root.len() + IV_BYTES + SALT_BYTES);
            });
        }
    }
}

impl ZeroizeOnDrop for ProverBuffers {}

fn prove_with<R: Relation<Gf256>>(
    instance: &Instance,
    relation: &R,
    public: &R::PublicInput,
    witness: &[u8],
    mut fill: impl FnMut(&mut [u8]) -> Result<(), Error>,
) -> Result<Vec<u8>, Error> {
    if witness.len() != instance.witness_bytes || witness[..PAD_BYTES] != [0; PAD_BYTES] {
        return Err(Error::Witness);
    }
    let mut buffers = ProverBuffers {
        padded: witness.into(),
        root: [0; LEVEL.bytes()],
        iv_pre: [0; IV_BYTES],
        salt: [0; SALT_BYTES],
    };
    fill(&mut buffers.padded[..PAD_BYTES])?;
    fill(&mut buffers.root)?;
    fill(&mut buffers.iv_pre)?;
    fill(&mut buffers.salt)?;
    let tape = Tape::extended(LEVEL, &buffers.root, &buffers.iv_pre, &buffers.salt)
        .map_err(|_| Error::Backend)?;
    proof::prove::<Gf256, R>(
        &instance.context,
        relation,
        public,
        &instance.mu,
        &buffers.padded,
        &tape,
    )
    .map_err(|error| match error {
        ProofError::WitnessRejected => Error::Witness,
        _ => Error::Backend,
    })
}

fn fill_random(bytes: &mut [u8]) -> Result<(), Error> {
    SysRng.try_fill_bytes(bytes).map_err(|_| Error::Entropy)
}

/// Prove the fixed identifier derivation with fresh entropy. The relation
/// must leave witness bits `[0, 256)` free for the CRT gate labels.
pub(super) fn prove<R: Relation<Gf256>>(
    relation: &R,
    statement: &[u8],
    public: &R::PublicInput,
    witness: &[u8],
) -> Result<Vec<u8>, Error> {
    let instance = prepare(Purpose::Derivation, relation, statement)?;
    prove_with(&instance, relation, public, witness, fill_random)
}

/// Prove the affine execution subrelation using its own statement and namespace.
/// Reserve the same 256-bit private pad as for identifier derivation.
pub(super) fn prove_execution<R: Relation<Gf256>>(
    relation: &R,
    statement: &[u8],
    public: &R::PublicInput,
    witness: &[u8],
) -> Result<Vec<u8>, Error> {
    let instance = prepare(Purpose::Execution, relation, statement)?;
    prove_with(&instance, relation, public, witness, fill_random)
}

fn verify_for<R: Relation<Gf256>>(
    purpose: Purpose,
    relation: &R,
    statement: &[u8],
    public: &R::PublicInput,
    proof: &[u8],
) -> Result<(), Error> {
    let instance = prepare(purpose, relation, statement)?;
    if proof.len() != instance.proof_bytes {
        return Err(Error::Rejected);
    }
    proof::verify::<Gf256, R>(&instance.context, relation, public, &instance.mu, proof)
        .map_err(|_| Error::Rejected)
}

/// Prove one block of the client's fresh encryption relation.
pub(super) fn prove_input<R: Relation<Gf256>>(
    relation: &R,
    statement: &[u8],
    public: &R::PublicInput,
    witness: &[u8],
) -> Result<Vec<u8>, Error> {
    let instance = prepare(Purpose::Input, relation, statement)?;
    prove_with(&instance, relation, public, witness, fill_random)
}

/// Verify a single client block against the input transcript.
pub(super) fn verify_input<R: Relation<Gf256>>(
    relation: &R,
    statement: &[u8],
    public: &R::PublicInput,
    proof: &[u8],
) -> Result<(), Error> {
    verify_for(Purpose::Input, relation, statement, public, proof)
}

pub(super) fn prove_product<R: Relation<Gf256>>(
    relation: &R,
    statement: &[u8],
    public: &R::PublicInput,
    witness: &[u8],
) -> Result<Vec<u8>, Error> {
    let instance = prepare(Purpose::Product, relation, statement)?;
    prove_with(&instance, relation, public, witness, fill_random)
}

pub(super) fn verify_product<R: Relation<Gf256>>(
    relation: &R,
    statement: &[u8],
    public: &R::PublicInput,
    proof: &[u8],
) -> Result<(), Error> {
    verify_for(Purpose::Product, relation, statement, public, proof)
}

pub(super) fn prove_decryption<R: Relation<Gf256>>(
    relation: &R,
    statement: &[u8],
    public: &R::PublicInput,
    witness: &[u8],
) -> Result<Vec<u8>, Error> {
    let instance = prepare(Purpose::Decryption, relation, statement)?;
    prove_with(&instance, relation, public, witness, fill_random)
}

pub(super) fn verify_decryption<R: Relation<Gf256>>(
    relation: &R,
    statement: &[u8],
    public: &R::PublicInput,
    proof: &[u8],
) -> Result<(), Error> {
    verify_for(Purpose::Decryption, relation, statement, public, proof)
}

/// Verify exactly one identifier derivation proof.
pub(super) fn verify<R: Relation<Gf256>>(
    relation: &R,
    statement: &[u8],
    public: &R::PublicInput,
    proof: &[u8],
) -> Result<(), Error> {
    verify_for(Purpose::Derivation, relation, statement, public, proof)
}

/// Verify exactly one proof for the affine execution subrelation.
pub(super) fn verify_execution<R: Relation<Gf256>>(
    relation: &R,
    statement: &[u8],
    public: &R::PublicInput,
    proof: &[u8],
) -> Result<(), Error> {
    verify_for(Purpose::Execution, relation, statement, public, proof)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use iroha_zkp_vole::{
        codec::Field, quicksilver::ConstraintSystem, variant::EXTENDED_LAST_COUNTER,
    };

    use super::*;

    thread_local! {
        // Counts zero bytes observed before deallocation. Retains no secrets.
        pub(super) static CLEARED_BYTES: Cell<usize> = const { Cell::new(0) };
    }

    struct Bit(usize, usize);
    const BIT: Bit = Bit(264, 1);
    const STATEMENT: [u8; 288] = [0x53; 288];

    impl Relation<Gf256> for Bit {
        type PublicInput = bool;

        fn witness_bits(&self) -> usize {
            self.0
        }

        fn constraints(&self) -> usize {
            self.1
        }

        fn emit<C: ConstraintSystem<Field = Gf256>>(&self, public: &bool, system: &mut C) {
            let difference = system.add_bit(system.witness(PAD_BYTES * 8), *public);
            for _ in 0..self.1 {
                system.constrain(difference);
            }
        }
    }

    #[test]
    fn derivation_profile_matches_the_real_circuit_and_extended_codec() {
        let circuit = super::super::circuit::Circuit::get().expect("derivation circuit");
        let statement: [u8; 288] = std::array::from_fn(|i| i as u8);
        let instance = prepare(Purpose::Derivation, circuit, &statement).unwrap();
        let context = instance.context;
        assert_eq!(context.construction(), Construction::Extended);
        assert_eq!(context.construction().last_counter(), 0x000f_ffff);
        let params = context.params_for::<Gf256, _>(circuit).unwrap();
        let row = params.vole();
        assert_eq!(row.lambda(), SecurityLevel::L256);
        assert_eq!(
            (
                row.tau(),
                row.w_grind(),
                row.t_open(),
                row.n_leafcom(),
                row.d_zk(),
                row.n_mult()
            ),
            (22, 6, 225, 3, 7, 696),
        );
        assert_eq!(params.witness_bits(), 357_872);
        assert_eq!(params.constraints(), 716_322);
        assert!(!params.within_proven_hash_bounds());
        assert_eq!(instance.witness_bytes, 44_734);
        assert_eq!(instance.proof_bytes, 995_086);
        assert_eq!(
            Field::EXTENDED.map(|field| field.bytes_as(Construction::Extended, &params)),
            [939_414, 870, 128, 44_734, 192, 9_664, 32, 16, 32, 4],
        );
        // Independent SHAKE256(domain || le64(ell) || le64(C) || le64(len)
        // || statement || 08) for the 288 successive bytes 00..ff, 00..1f.
        assert_eq!(
            hex::encode(instance.mu),
            concat!(
                "2ce457b7e20ada63462c12b0f77cc30b4baa6a1df132146c59875eb2e638cdd6",
                "324aa40aca75c781ddc8822da7d835830ccc5afff46dce74779a53025d4b3f29"
            )
        );
        for i in 0..statement.len() {
            let mut changed = statement;
            changed[i] ^= 1;
            assert_ne!(
                prepare(Purpose::Derivation, circuit, &changed).unwrap().mu,
                instance.mu
            );
        }
    }

    #[test]
    fn derivation_rejects_every_changed_proof_field_on_a_real_opening() {
        use sha3::{Digest as _, Sha3_384};

        let circuit = super::super::circuit::Circuit::get().unwrap();
        let (witness, public) = circuit
            .trace(&[0x12; 48], &[0x23; 48], &[0x34; 32], &[256; 64])
            .unwrap();
        let statement = [
            [0x45; 48],
            public.function,
            public.key_image,
            public.output,
            public.identifier,
            public.packed,
        ]
        .concat();
        let instance = prepare(Purpose::Derivation, circuit, &statement).unwrap();
        // Pin the complete proof for the same public test inputs with and
        // without hardware acceleration. Only tests supply a fixed tape.
        let mut draw = 0x50;
        let mut proof = prove_with(&instance, circuit, &public, &witness, |out| {
            draw += 1;
            out.fill(draw);
            Ok(())
        })
        .unwrap();
        assert_eq!(
            hex::encode(Sha3_384::digest(&proof)),
            concat!(
                "9536da7fc229ccca2c25f0eb7790bf29d4f6e64f24a2d17f",
                "3723329e69f824bb116b16598d03967fa7bda63888d1eef6"
            )
        );
        verify(circuit, &statement, &public, &proof).unwrap();
        let params = instance.context.params_for::<Gf256, _>(circuit).unwrap();
        for field in Field::EXTENDED {
            let index = field.offset_as(Construction::Extended, &params);
            proof[index] ^= 1;
            assert_eq!(
                verify(circuit, &statement, &public, &proof),
                Err(Error::Rejected),
                "{field:?}"
            );
            proof[index] ^= 1;
        }
        let mut rebound = statement.clone();
        rebound[0] ^= 1;
        assert_eq!(
            verify(circuit, &rebound, &public, &proof),
            Err(Error::Rejected)
        );
    }

    #[test]
    fn affine_transcripts_match_independent_shake256_vectors() {
        // hashlib.shake_256(domain || le64(ell) || le64(C) || le64(len)
        // || i mod 256 for each statement byte || 08).digest(64)
        for (purpose, expected) in [
            (
                Purpose::Input,
                concat!(
                    "69173351be2ee680116dc796edccd2d41d3a1e0c4a498f6d3057fe02ff0077be",
                    "6b2a59a2b0c66018d6f393062ac8708f8fc364e5177b128f265446d524a72648"
                ),
            ),
            (
                Purpose::Execution,
                concat!(
                    "d6d4f03d53094c13ea5409ceff67803a7ce52a676b2d0bb7f7099ce75e9d71e3",
                    "3e7c30bedeae156698eedd262e8b65b21d4ae753c1be6147f714d331c0ae6550"
                ),
            ),
            (
                Purpose::Product,
                concat!(
                    "6488abeb8622dd0e38eb379f2c0bb8002b2f3b87b2a055f8aa8448f720da7964",
                    "c4fcdedeae2adef06e48abcd4d70d45fb766f2d81f9c11d5c4eaf5f11a38e105"
                ),
            ),
            (
                Purpose::Decryption,
                concat!(
                    "304e69aad8e332cd9cb03483239c8ea6c11b74697d764fef1f4315cf427814b4",
                    "9205e0fd8c5625628d32519843d57d0497595dca377808e7e3274d777b754e4a"
                ),
            ),
        ] {
            let row = purpose.workload().unwrap();
            let bits = row.params.witness_bits();
            let shape = Bit(bits, row.params.constraints() - bits);
            let mut statement: Vec<_> = (0..row.statement_bytes).map(|i| i as u8).collect();
            let instance = prepare(purpose, &shape, &statement).unwrap();
            assert_eq!(hex::encode(instance.mu), expected);
            for i in 0..row.statement_bytes {
                statement[i] ^= 1;
                assert_ne!(
                    prepare(purpose, &shape, &statement).unwrap().mu,
                    instance.mu
                );
                statement[i] ^= 1;
            }
        }
    }

    #[test]
    fn every_workload_matches_the_codec_and_reports_its_hash_inputs() {
        let rows = proof_workload().unwrap();
        assert_eq!(rows.map(|r| r.repetitions), [128, 65, 48, 256, 1]);
        assert_eq!(rows.map(|r| r.statement_bytes), [288, 288, 1056, 288, 288]);
        assert_eq!(
            rows.map(|r| r.params.vole_hash_len()),
            [2_190_798, 3_127_446, 1_809_790, 2_224_142, 357_878]
        );
        assert_eq!(
            rows.map(|r| r.params.constraints() + 1),
            [4_377_733, 6_265_637, 3_619_520, 4_438_154, 716_323]
        );
        assert!(rows.iter().all(|r| !r.params.within_proven_hash_bounds()));
        assert_eq!(
            rows.iter()
                .map(|r| r.repetitions * r.proof_bytes as u64)
                .sum::<u64>(),
            3_141_303_188
        );
        for (purpose, row) in [
            Purpose::Input,
            Purpose::Execution,
            Purpose::Product,
            Purpose::Decryption,
            Purpose::Derivation,
        ]
        .into_iter()
        .zip(rows)
        {
            let bits = row.params.witness_bits();
            let emitted = row.params.constraints() - bits;
            let statement = vec![0; row.statement_bytes];
            let instance = prepare(purpose, &Bit(bits, emitted), &statement).unwrap();
            assert_eq!(instance.proof_bytes, row.proof_bytes);
            assert!(prepare(purpose, &Bit(bits - 8, emitted), &statement).is_err());
            assert!(prepare(purpose, &Bit(bits, emitted - 1), &statement).is_err());
            assert!(prepare(purpose, &Bit(bits, emitted), &statement[1..]).is_err());
        }
    }

    // Evaluate the length-dependent terms from ProofParams::new with
    // integer numerators. Each sum budgets one fixed comparison per proof,
    // under the uniform-seed conditions of the respective hash lemma.
    // These are not whole-proof, adaptive-query or composition bounds.
    #[test]
    fn extended_hash_terms_cover_all_five_actual_relation_lengths() {
        use iroha_zkp_vole::params::{PROVEN_VOLE_HASH_LEN, PROVEN_ZK_HASH_LEN};
        let rows = proof_workload().unwrap();
        let (mut v, mut z) = (0u128, 0u128);
        let unit = 1u128 << 64;
        for row in rows {
            let params = row.params;
            assert_eq!(params.vole().lambda(), SecurityLevel::L256);
            assert_eq!(params.vole().d_zk(), 7);
            assert!(params.vole_hash_len() > PROVEN_VOLE_HASH_LEN);
            assert!(params.constraints() + 1 > PROVEN_ZK_HASH_LEN);
            let ell = (params.vole_hash_len() - 1) as u128;
            let c = (params.constraints() + 1) as u128;
            let repetitions = u128::from(row.repetitions);
            let term = |length: u128, power: u32| {
                length
                    .checked_pow(power)
                    .and_then(|n| unit.checked_add(n))
                    .and_then(|n| n.checked_mul(repetitions))
                    .expect("exact fixed-comparison term")
            };
            v = v.checked_add(term(ell, 5)).unwrap();
            z = z.checked_add(term(c, 2)).unwrap();
        }
        // Independently computed using arbitrary-precision integers. Denominators
        // are 2^(4*256+64) for VOLEHash and 2^(256+64) for ZKHash.
        assert_eq!(v, 40_772_385_643_765_037_912_662_053_181_948_954);
        assert_eq!(z, 9_186_489_225_396_246_393_570);
        assert!(v < 1 << 115 && z < 1 << 73);
    }

    #[test]
    fn compact_codec_matches_independent_field_lengths_for_every_relation() {
        // The extended 256s row uses 21 correction strings plus a masked
        // witness. The remaining fields have fixed overhead.
        for row in proof_workload().unwrap() {
            let bytes = row.params.witness_bits() / 8;
            let fields = Field::EXTENDED.map(|f| f.bytes_as(Construction::Extended, &row.params));
            assert_eq!(
                fields,
                [21 * bytes, 870, 128, bytes, 192, 9664, 32, 16, 32, 4]
            );
            assert_eq!(row.proof_bytes, 22 * bytes + 10_938);
            assert_eq!(fields.iter().sum::<usize>(), row.proof_bytes);
            assert_eq!(row.params.vole(), FAEST_256S.vole());
        }
    }

    // Small fixed-tape and erasure checks use the transcript directly. Real
    // proof entry points accept only the five exact circuit dimensions.
    fn bit_proof(public: bool, witness: &[u8]) -> Result<Vec<u8>, Error> {
        let instance = transcript(Purpose::Execution, &BIT, &STATEMENT)?;
        prove_with(&instance, &BIT, &public, witness, fill_random)
    }

    fn check_bit(statement: &[u8], public: bool, bytes: &[u8]) -> Result<(), Error> {
        let instance = transcript(Purpose::Execution, &BIT, statement)?;
        proof::verify::<Gf256, _>(&instance.context, &BIT, &public, &instance.mu, bytes)
            .map_err(|_| Error::Rejected)
    }

    #[test]
    fn dimensions_are_bound_to_the_proof_purpose() {
        let shape = Bit(357_872, 358_450);
        let statement = [0; 288];
        for bad in [Bit(357_864, 358_450), Bit(357_872, 358_451)] {
            assert_eq!(verify(&bad, &statement, &true, &[]), Err(Error::Bounds));
        }
        assert_eq!(prove(&BIT, &STATEMENT, &true, &[]), Err(Error::Bounds));
        assert_eq!(
            prove_input(&shape, &statement, &true, &[]),
            Err(Error::Bounds)
        );
        assert_eq!(
            verify_input(&shape, &statement, &true, &[]),
            Err(Error::Bounds)
        );
        // Even identical lengths, dimensions and public bytes bind to two
        // different transcripts under the two protocol namespaces.
        assert_ne!(
            prepare(Purpose::Derivation, &shape, &statement).unwrap().mu,
            transcript(Purpose::Execution, &shape, &statement)
                .unwrap()
                .mu
        );
        for len in [0, 240, 287, 289] {
            assert_eq!(
                verify(&shape, &vec![0; len], &true, &[]),
                Err(Error::Bounds)
            );
        }
        for len in [287, 289] {
            assert_eq!(
                verify_execution(&BIT, &vec![0; len], &true, &[]),
                Err(Error::Bounds)
            );
        }
        for bad in [
            Bit(256, 1),
            Bit(265, 1),
            Bit((1 << 22) + 8, 1),
            Bit(264, 0),
            Bit(264, (1 << 24) + 1),
        ] {
            assert_eq!(
                verify_execution(&bad, &STATEMENT, &true, &[]),
                Err(Error::Bounds)
            );
        }
        assert_eq!(
            prove_execution(&BIT, &STATEMENT, &true, &[]),
            Err(Error::Bounds)
        );
        let statement: [u8; 288] = std::array::from_fn(|i| i as u8);
        let instance = transcript(Purpose::Execution, &BIT, &statement).unwrap();
        assert_eq!(instance.proof_bytes, 11_664);
        assert_eq!(
            hex::encode(instance.mu),
            concat!(
                "47a3a4153245af551de5040f739c7a7874371d303992836dc7a598ba05705769",
                "fa5a048b24326c94adc63db98f4abd30665caf7229144c7b5cf11855d717eff6"
            )
        );
        assert_eq!(bit_proof(true, &[]), Err(Error::Witness));
        let mut witness = [0; 33];
        witness[0] = 1;
        assert_eq!(bit_proof(false, &witness), Err(Error::Witness));
    }

    #[test]
    fn prover_buffers_clear_on_success_rejection_partial_entropy_and_unwind() {
        fn requires_erasure<T: ZeroizeOnDrop>() {}
        requires_erasure::<Tape>();
        requires_erasure::<ProverBuffers>();
        let instance = transcript(Purpose::Execution, &BIT, &STATEMENT).unwrap();
        let mut witness = [0; 33];
        witness[32] = 1;
        let cleared = || CLEARED_BYTES.with(|v| v.replace(0));
        cleared();
        let mut draws = Vec::new();
        let proof = prove_with(&instance, &BIT, &true, &witness, |bytes| {
            draws.push(bytes.len());
            bytes.fill(draws.len() as u8);
            Ok(())
        })
        .unwrap();
        assert_eq!(draws, [32, 32, 16, 32]);
        assert_eq!(cleared(), 113);
        assert_eq!(&witness[..32], &[0; 32]);
        assert_eq!(check_bit(&STATEMENT, true, &proof), Ok(()));
        let params = instance.context.params_for::<Gf256, _>(&BIT).unwrap();
        let fields = codec::decode_as(Construction::Extended, &params, &proof).unwrap();
        assert_eq!(fields.iv_pre, &[3; 16]);
        assert_eq!(fields.salt, Some(&[4; 32]));
        // Fixed-tape regression for this test relation in the execution namespace.
        assert_eq!(fields.counter, 547);
        assert_eq!(
            hex::encode(fields.challenge),
            "ca2dc153efea2bd4c36c6238a8fe8a73fb8206a9c30282e6f44a034398d7bc03"
        );

        assert_eq!(bit_proof(false, &witness), Err(Error::Witness));
        assert_eq!(cleared(), 113);
        let mut n = 0;
        let result = prove_with(&instance, &BIT, &true, &witness, |bytes| {
            n += 1;
            if n == 4 {
                bytes[0] = 1;
                return Err(Error::Entropy);
            }
            bytes.fill(1);
            Ok(())
        });
        assert_eq!(result, Err(Error::Entropy));
        assert_eq!(cleared(), 113);
        let unwind = std::panic::catch_unwind(|| {
            prove_with(&instance, &BIT, &true, &witness, |bytes| {
                bytes.fill(9);
                panic!("interrupted fill")
            })
        });
        assert!(unwind.is_err());
        assert_eq!(cleared(), 113);
    }

    #[test]
    fn proofs_are_fresh_and_reject_statement_and_field_mutations() {
        let mut witness = [0; 33];
        witness[32] = 1;
        let mut proof = bit_proof(true, &witness).expect("first proof");
        let other = bit_proof(true, &witness).expect("second proof");
        assert_ne!(proof, other);
        assert_eq!(check_bit(&STATEMENT, true, &proof), Ok(()));
        assert_eq!(check_bit(&STATEMENT, false, &proof), Err(Error::Rejected));
        let mut changed = STATEMENT;
        changed[287] ^= 1;
        assert_eq!(check_bit(&changed, true, &proof), Err(Error::Rejected));
        assert_eq!(
            check_bit(&STATEMENT, true, &proof[1..]),
            Err(Error::Rejected)
        );
        proof.push(0);
        assert_eq!(check_bit(&STATEMENT, true, &proof), Err(Error::Rejected));
        proof.pop();

        let instance = transcript(Purpose::Execution, &BIT, &STATEMENT).unwrap();
        let params = instance.context.params_for::<Gf256, _>(&BIT).unwrap();
        for field in Field::EXTENDED {
            let index = field.offset_as(Construction::Extended, &params);
            proof[index] ^= 1;
            assert_eq!(
                check_bit(&STATEMENT, true, &proof),
                Err(Error::Rejected),
                "{field:?}"
            );
            proof[index] ^= 1;
        }
        let counter = Field::Counter.offset_as(Construction::Extended, &params);
        proof[counter..].copy_from_slice(&(EXTENDED_LAST_COUNTER + 1).to_le_bytes());
        assert_eq!(check_bit(&STATEMENT, true, &proof), Err(Error::Rejected));
    }
}
