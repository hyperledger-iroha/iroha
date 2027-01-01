//! Dedicated XMSS STARK. A prepared statement binds an ordered Commit batch.
//! The proof has no per-signature fields. Two sumchecks link private XMSS
//! verification to the batched Keccak GKR and a single joint WHIR opening.

mod public;
mod wiring;
mod witness;

use fastpq_prover::XmssRelation;
use fastpq_xmss_kernel::verify_xmss_kernel;
use fiat_shamir_prover::ProverState;
use keccak_gkr::{Shape, Witness};
use lean_xmss::LeanXmssSignature as Signature;
use primitives::field::F64;
use verifier::Digest;

use crate::fixture::Batch;
pub(crate) use public::{Statement, counts, prepare};

const RATE_LOG: usize = 2;
const DEPTH: usize = 12;
// The two high ordinal bits select one of three groups of columns.
// The fourth group is virtual. Low bits select a vote within a column.
const STRIDE: usize = 512;
const LOCAL: usize = 160;
const GROUPS: usize = 3;
const GROUP_BITS: usize = 2;
const _: () = assert!(GROUPS * LOCAL <= STRIDE);

/// Number and bit width of operands at each level of the WOTS+C addition
/// tree. Pass an odd final operand to the next level without adding zero.
const ADDERS: [(usize, usize); 7] = [(80, 2), (40, 3), (20, 4), (10, 5), (5, 6), (3, 7), (2, 8)];
const CARRIES: usize = 232;

const MAX_PROOF_BYTES: usize = 1 << 20;
const DOMAIN: &[u8] = b"iroha:fastpq:xmss-160:shared80x3-gkr12-whir4:v1";

/// The count determines both the active votes and the shape. Bind it
/// separately from the root, including for equal padded dimensions.
fn binding(statement: &Statement) -> [u8; 32] {
    let mut preimage = [0; 40];
    preimage[..8].copy_from_slice(&(statement.count as u64).to_be_bytes());
    preimage[8..].copy_from_slice(&statement.root);
    primitives::hash::hash(&preimage)
}

fn shape(statement: &Statement) -> Shape {
    // The checked WHIR configuration requires at least two blocks.
    Shape::new(statement.count.div_ceil(GROUPS).max(2) * STRIDE, DEPTH)
}

/// Put the first group (including all root owners for the long fixture)
/// first. Interleave the other groups level by level, with authentication
/// last. Any key can still use all 32 levels, including across a large gap.
/// A zero suffix becomes repeated padding blocks for the Keccak prover.
fn column(group: usize, row: usize) -> usize {
    const USED: usize = 149;
    if row >= USED {
        return GROUPS * USED + group * (LOCAL - USED) + row - USED;
    }
    if group == 0 {
        return row;
    }
    let rank = match row {
        94..126 => USED - 32 + row - 94,
        126.. => row - 32,
        _ => row,
    };
    USED + (GROUPS - 1) * rank + group - 1
}

fn position(v: usize, blocks: usize, row: usize) -> usize {
    column(v / blocks, row) * blocks + v % blocks
}

fn pack(inputs: &[[u64; 25]], shape: Shape) -> Vec<[u64; 25]> {
    let mut packed = vec![[0; 25]; shape.n()];
    for (v, vote) in inputs.as_chunks::<LOCAL>().0.iter().enumerate() {
        for (row, &state) in vote.iter().enumerate() {
            packed[position(v, shape.n_blocks(), row)] = state;
        }
    }
    packed
}

#[derive(Clone)]
pub(crate) struct Proof {
    bytes: Vec<u8>,
}

impl Proof {
    pub(crate) fn proof_bytes(&self) -> usize {
        self.bytes.len()
    }

    pub(crate) fn payload_bytes(&self) -> usize {
        self.proof_bytes()
    }

    pub(crate) fn corrupt(&mut self) {
        self.bytes[0] ^= 1;
    }

    /// Only the receiver's independently authenticated statement is trusted.
    pub(crate) fn verify(&self, statement: &Statement) -> bool {
        if self.bytes.is_empty() || self.bytes.len() > MAX_PROOF_BYTES {
            return false;
        }
        let Some(air) = XmssRelation::new(statement.count, statement.root) else {
            return false;
        };
        let log_n = shape(statement).n_log();
        verify_xmss_kernel(
            primitives::hash::hash(DOMAIN),
            binding(statement),
            log_n,
            &self.bytes,
            |transcript| wiring::verify(transcript, &air, statement.count, log_n),
        )
        .is_ok()
    }
}

pub(crate) fn prove(batch: &Batch, signatures: &[Signature]) -> Option<Proof> {
    if signatures.len() > 21 * crate::fixture::MAX_QCS {
        return None;
    }
    let (statement, inputs) = witness::inputs(batch, signatures)?;
    let bytes = prove_states(&statement, &inputs)?;
    Some(Proof { bytes })
}

fn prove_states(statement: &Statement, inputs: &[[u64; 25]]) -> Option<Vec<u8>> {
    let air = XmssRelation::new(statement.count, statement.root)?;
    if inputs.len() != statement.count * LOCAL {
        return None;
    }
    let shape = shape(statement);
    let inputs = pack(inputs, shape);
    let mu = shape.stack_log();
    let config = verifier::derive_config(mu, RATE_LOG).ok()?;
    let mut storage = primitives::uninit_vec::<F64>(1 << mu);
    // Only elide actual zero states. The full domain, including their
    // permutation outputs, stays in both the commitment and the wiring.
    let written = inputs.iter().rposition(|s| *s != [0; 25])? + 1;
    let witness = Witness::generate(shape, &inputs[..written], &mut storage);
    // SAFETY: the pinned generator initializes the full stack, including
    // zero-padding unused slots and padding the final block of instances.
    // The slice has exactly 2^stack_log words and no spare tail.
    let mut committed = unsafe { primitives::assume_init_vec(storage) };
    let held = shape.committed_len();
    let mut ps = ProverState::new(
        Digest(primitives::hash::hash(DOMAIN)).words(),
        Digest(binding(statement)).words(),
    );
    let (commitment, data) = pcs::whir::commit(&committed[..held], mu, RATE_LOG);
    ps.add_root(&commitment.root);
    let ood = pcs::ood::ood_sample(&mut ps, &committed[..held], mu);
    let claim = wiring::prove(&mut ps, &air, shape, statement.count, &inputs);
    drop(inputs);
    let opening = witness.prove(&mut ps, &committed, &claim);
    drop(witness);
    let ring = opening.into_pcs_claims(0);
    committed.truncate(held);
    pcs::stack_open::open_batch_mixed_whir_stacked(
        &mut ps,
        committed,
        data,
        &config,
        &[ood],
        &ring,
    )
    .ok()?;
    let bytes = ps.into_proof();
    (bytes.len() <= MAX_PROOF_BYTES).then_some(bytes)
}

#[cfg(test)]
mod tests;
