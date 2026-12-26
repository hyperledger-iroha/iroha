//! Fixed-width charges for the typed opening. Omit container metadata.
use super::*;
use p3_merkle_tree::PrunedMerklePaths;
use p3_whir::{QueryOpenings, SharedProofOpening};

type Frontier = PrunedMerklePaths<F, 8>;

#[derive(Default)]
struct Volume {
    roots: usize,
    siblings: usize,
    base_rows: usize,
    ext_rows: usize,
    base_words: usize,
    ext_words: usize,
}

impl Volume {
    fn bytes(&self) -> usize {
        64 * (self.roots + self.siblings)
            + 8 * (self.base_words + self.base_rows)
            + 32 * (self.ext_words + self.ext_rows)
    }
    fn ext(&mut self, opening: &SharedProofOpening<E, Frontier>) {
        self.ext_rows += opening.rows.iter().map(Vec::len).sum::<usize>();
        self.siblings += opening.proof.sibling_hashes.len();
    }
    fn rows(&mut self, opening: &QueryOpenings<F, E, Frontier>) {
        match opening {
            QueryOpenings::Extension(o) => self.ext(o),
            QueryOpenings::Base(o) => {
                self.base_rows += o.rows.iter().map(Vec::len).sum::<usize>();
                self.siblings += o.proof.sibling_hashes.len();
            }
        }
    }
}

pub(super) fn record(root: &Cap, p: &Proof) {
    let mut v = Volume {
        ext_words: p.evals.len(),
        ..Volume::default()
    };
    let eval_bytes = v.bytes();
    for s in &p.sumchecks {
        v.ext_words += 1 + s.round_coefficients.iter().map(Vec::len).sum::<usize>();
        v.base_words += s.pow_witnesses.len();
    }
    v.roots += p
        .sumcheck_mask_commitments
        .iter()
        .map(Cap::num_roots)
        .sum::<usize>();
    let sumcheck_bytes = v.bytes() - eval_bytes;
    for r in &p.rounds {
        v.roots += r.commitment.num_roots() + r.mask_commitment.num_roots();
        v.ext_words += r.ood_answers.len();
        v.base_words += 1; // typed pow_witness, even with no grinding
        v.rows(&r.openings);
    }
    let switches = v.bytes() - sumcheck_bytes - eval_bytes;
    let before = v.bytes();
    let b = &p.base_case;
    v.roots += b.fresh_main_commitment.num_roots()
        + b.fresh_mask_commitments
            .iter()
            .map(Cap::num_roots)
            .sum::<usize>();
    let reveals = 1
        + b.blinded_message.len()
        + b.blinded_randomness.len()
        + b.blinded_masks
            .iter()
            .map(|x| x.message.len() + x.randomness.len())
            .sum::<usize>();
    v.ext_words += reveals;
    v.base_words += 1; // terminal pow_witness
    v.rows(&b.source_openings);
    v.ext(&b.fresh_main_openings);
    for pair in &b.mask_openings {
        v.ext(&pair.carried);
        v.ext(&pair.fresh);
    }
    let proof = v.bytes();
    let commit = 64 * root.num_roots();
    println!(
        "whir_payload commit={commit} evals={eval_bytes} sumcheck={sumcheck_bytes} switches={switches} base_case={} base_case_reveals={} opening={proof} total={} internal_digests={} frontier_digests={} base_row_words={} quartic_row_words={} base_scalars={} quartic_scalars={}",
        proof - before,
        32 * reveals,
        commit + proof,
        v.roots,
        v.siblings,
        v.base_rows,
        v.ext_rows,
        v.base_words,
        v.ext_words
    );
}
