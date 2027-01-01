//! Dedicated XMSS STARK. A prepared statement binds an ordered Commit batch.
//! The proof has no per-signature fields. Two sumchecks link private XMSS
//! verification to one or two Keccak domains with one batched WHIR opening.

mod domains;
mod public;
mod wiring;
#[cfg(feature = "prover")]
mod witness;

use fastpq_prover::XmssRelation;
#[cfg(feature = "prover")]
use fastpq_xmss_kernel::StackLayout;
use fastpq_xmss_kernel::verify_xmss_kernel;
#[cfg(feature = "prover")]
use fiat_shamir_prover::ProverState;
#[cfg(feature = "prover")]
use keccak_gkr::{Shape, Witness};
#[cfg(feature = "prover")]
use lean_xmss::LeanXmssSignature as Signature;
#[cfg(feature = "prover")]
use primitives::field::F64;
#[cfg(feature = "prover")]
use verifier::Digest;

#[cfg(feature = "prover")]
use crate::schedule::Batch;
pub(crate) use public::{Statement, counts, prepare};

#[cfg(feature = "prover")]
const RATE_LOG: usize = 2;
#[cfg(feature = "prover")]
const DEPTH: usize = 12;
// Each logical row is a consecutive run of active vote ranks. The last
// physical Keccak block is the only written block that can need padding.
const STRIDE: usize = 512;
const LOCAL: usize = 160;

/// Number and bit width of operands at each level of the WOTS+C addition
/// tree. Pass an odd final operand to the next level without adding zero.
const ADDERS: [(usize, usize); 7] = [(80, 2), (40, 3), (20, 4), (10, 5), (5, 6), (3, 7), (2, 8)];
const CARRIES: usize = 232;

pub(crate) const MAX_PROOF_BYTES: usize = 1 << 20;
const DOMAIN: &[u8] = b"iroha:fastpq:xmss-160:batch80-gkr12-whir4:v1";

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
    domains: Vec<usize>,
}

impl Layout {
    fn new(statement: &Statement) -> Option<Self> {
        let n = statement.count;
        let widths = &statement.widths;
        if !(1..=21 * crate::schedule::MAX_QCS).contains(&n)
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
        let domains = domains::plan(offsets[LOCAL]);
        Some(Self {
            offsets,
            depth,
            domains,
        })
    }

    fn interval(&self, row: usize) -> std::ops::Range<usize> {
        self.offsets[row]..self.offsets[row + 1]
    }

    fn written(&self) -> usize {
        self.offsets[LOCAL]
    }

    /// Wiring spans a virtual cube. Each Keccak domain covers a
    /// disjoint aligned subcube. The unused suffix has zero projections.
    fn log_n(&self) -> usize {
        self.written().max(2 * STRIDE).next_power_of_two().ilog2() as usize
    }

    fn domain_logs(&self) -> Vec<usize> {
        self.domains.iter().map(|n| n.ilog2() as usize).collect()
    }

    #[cfg(feature = "prover")]
    fn pack(&self, inputs: &[[u64; 25]]) -> Vec<[u64; 25]> {
        let mut packed = vec![[0; 25]; self.domains.iter().sum()];
        for row in 0..LOCAL {
            for (rank, target) in packed[self.interval(row)].iter_mut().enumerate() {
                *target = inputs[rank * LOCAL + row];
            }
        }
        packed
    }
}

impl Statement {
    /// Logical states, physical blocks with data and ordered domain sizes.
    pub(crate) fn trace_counts(&self) -> (usize, usize, Vec<usize>) {
        let layout = Layout::new(self).expect("prepared statement");
        (
            layout.written(),
            layout.written().div_ceil(STRIDE),
            layout.domains,
        )
    }
}

#[derive(Clone)]
pub(crate) struct Proof {
    pub(crate) bytes: Vec<u8>,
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
        verify_xmss_kernel(
            primitives::hash::hash(DOMAIN),
            binding(statement),
            &layout.domain_logs(),
            &self.bytes,
            |transcript| wiring::verify(transcript, &air, &layout),
        )
        .is_ok()
    }
}

#[cfg(feature = "prover")]
pub(crate) fn prove(batch: &Batch, signatures: &[Signature]) -> Option<Proof> {
    if signatures.len() > 21 * crate::schedule::MAX_QCS {
        return None;
    }
    let (statement, inputs) = witness::inputs(batch, signatures)?;
    let bytes = prove_states(&statement, &inputs)?;
    Some(Proof { bytes })
}

#[cfg(feature = "prover")]
fn prove_states(statement: &Statement, inputs: &[[u64; 25]]) -> Option<Vec<u8>> {
    let air = XmssRelation::new(statement.count, statement.root)?;
    if inputs.len() != statement.count * LOCAL {
        return None;
    }
    let layout = Layout::new(statement)?;
    let inputs = layout.pack(inputs);
    let mut ps = ProverState::new(
        Digest(primitives::hash::hash(DOMAIN)).words(),
        Digest(binding(statement)).words(),
    );
    let stack = StackLayout::new(&layout.domain_logs())?;
    let config = verifier::derive_config(stack.log, RATE_LOG).ok()?;
    let mut blocks = Vec::with_capacity(layout.domains.len());
    let mut start = 0;
    for &size in &layout.domains {
        let shape = Shape::new(size, DEPTH);
        let mut storage = primitives::uninit_vec::<F64>(1 << shape.stack_log());
        let end = (start + size).min(layout.written());
        let witness = Witness::generate(shape, &inputs[start..end], &mut storage);
        // SAFETY: the pinned generator initializes the entire block,
        // including spare slots and zero padding of the last domain.
        let block = unsafe { primitives::assume_init_vec(storage) };
        blocks.push((shape, witness, block));
        start += size;
    }
    // The head is already in stack order. Preserve the tail's local view
    // for its GKR, including any head words that fall in its spare slots.
    let mut committed = std::mem::take(&mut blocks[0].2);
    if let Some((_, _, tail)) = blocks.get_mut(1) {
        committed.resize(1 << stack.log, F64(0));
        stack.place_tail(&mut committed, tail);
    }
    let held = &committed[..stack.words()];
    let (commitment, data) = pcs::whir::commit(held, stack.log, RATE_LOG);
    ps.add_root(&commitment.root);
    let ood = pcs::ood::ood_sample(&mut ps, held, stack.log);
    let claims = wiring::prove(&mut ps, &air, &layout, &inputs);
    drop(inputs);
    if claims.len() != blocks.len() {
        return None;
    }
    // Bind every set of 64 slices before sampling the shared ring map.
    // All lifted points refer to the whole stack at offset zero.
    let mut ring = pcs::stack_open::RingSwitchOpen {
        offset: 0,
        claims: Vec::with_capacity(blocks.len()),
    };
    for (i, ((shape, witness, block), claim)) in blocks.into_iter().zip(claims).enumerate() {
        let local = if i == 0 {
            &committed[..1 << shape.stack_log()]
        } else {
            &block
        };
        let opening = witness.prove(&mut ps, local, &claim);
        for mut claim in opening.into_pcs_claims(0).claims {
            let mut point = claim.suffix_point.into_iter().map(wiring::encode).collect();
            stack.lift(i, &mut point);
            claim.suffix_point = point.into_iter().map(wiring::decode).collect();
            ring.claims.push(claim);
        }
    }
    committed.truncate(stack.words());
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
