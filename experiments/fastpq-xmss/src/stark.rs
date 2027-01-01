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
// Each logical row is a consecutive run of active vote ranks. The last
// physical Keccak block is the only written block that can need padding.
const STRIDE: usize = 512;
const LOCAL: usize = 160;

/// Number and bit width of operands at each level of the WOTS+C addition
/// tree. Pass an odd final operand to the next level without adding zero.
const ADDERS: [(usize, usize); 7] = [(80, 2), (40, 3), (20, 4), (10, 5), (5, 6), (3, 7), (2, 8)];
const CARRIES: usize = 232;

const MAX_PROOF_BYTES: usize = 1 << 20;
const DOMAIN: &[u8] = b"iroha:fastpq:xmss-160:dense80-gkr12-whir4:v1";

/// Bind the entire independently prepared routing description before the
/// commitment. Widths are fixed-size public data, never prover advice.
fn binding(statement: &Statement) -> [u8; 32] {
    let mut preimage = [0; 104];
    preimage[..8].copy_from_slice(&(statement.count as u64).to_be_bytes());
    preimage[8..40].copy_from_slice(&statement.root);
    for (dst, width) in preimage[40..]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(statement.widths)
    {
        *dst = width.to_be_bytes();
    }
    primitives::hash::hash(&preimage)
}

/// Row starts, including the end sentinel. An empty interval contributes
/// zero to both projections, even though Keccak(0) itself is nonzero.
struct Layout {
    offsets: [usize; LOCAL + 1],
    depth: usize,
}

impl Layout {
    fn new(statement: &Statement) -> Option<Self> {
        let n = statement.count;
        let widths = &statement.widths;
        if !(1..=21 * crate::fixture::MAX_QCS).contains(&n)
            || usize::from(widths[0]) != n
            || widths[31] == 0
            || widths.windows(2).any(|w| w[0] < w[1])
        {
            return None;
        }
        let depth = n.next_power_of_two().ilog2() as usize;
        let mut offsets = [0; LOCAL + 1];
        for row in 0..LOCAL {
            let len = match row {
                94..126 => usize::from(widths[row - 94]),
                128..141 if row > 127 + depth => 0,
                149.. => 0,
                _ => n,
            };
            offsets[row + 1] = offsets[row] + len;
        }
        Some(Self { offsets, depth })
    }

    fn interval(&self, row: usize) -> std::ops::Range<usize> {
        self.offsets[row]..self.offsets[row + 1]
    }

    fn written(&self) -> usize {
        self.offsets[LOCAL]
    }

    fn shape(&self) -> Shape {
        // The checked WHIR configuration requires at least two blocks.
        Shape::new(self.written().max(2 * STRIDE), DEPTH)
    }

    fn pack(&self, inputs: &[[u64; 25]]) -> Vec<[u64; 25]> {
        let mut packed = vec![[0; 25]; self.shape().n()];
        for row in 0..LOCAL {
            for (rank, target) in packed[self.interval(row)].iter_mut().enumerate() {
                *target = inputs[rank * LOCAL + row];
            }
        }
        packed
    }
}

impl Statement {
    /// Logical states, physical blocks with data and full committed domain.
    pub(crate) fn trace_counts(&self) -> (usize, usize, usize) {
        let layout = Layout::new(self).expect("prepared statement");
        (
            layout.written(),
            layout.written().div_ceil(STRIDE),
            layout.shape().n(),
        )
    }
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
        let Some(layout) = Layout::new(statement) else {
            return false;
        };
        let log_n = layout.shape().n_log();
        verify_xmss_kernel(
            primitives::hash::hash(DOMAIN),
            binding(statement),
            log_n,
            &self.bytes,
            |transcript| wiring::verify(transcript, &air, &layout, log_n),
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
    let layout = Layout::new(statement)?;
    let shape = layout.shape();
    let inputs = layout.pack(inputs);
    let mu = shape.stack_log();
    let config = verifier::derive_config(mu, RATE_LOG).ok()?;
    let mut storage = primitives::uninit_vec::<F64>(1 << mu);
    // Only elide actual zero states. The full domain, including their
    // permutation outputs, stays in both the commitment and the wiring.
    let written = layout.written();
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
    let claim = wiring::prove(&mut ps, &air, shape, &layout, &inputs);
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
