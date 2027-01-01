//! Compile the per-vote wiring into linear projections of actual Keccak
//! bits followed by a degree-ten polynomial. Every vote uses this map.

#[cfg(feature = "prover")]
use super::State;
use super::{
    super::{ADDERS, CARRIES},
    LOCAL,
};
use fastpq_prover::{XmssGate, XmssRelation};
use primitives::{
    field::{F64, F192 as F},
    multilinear::eq_table_serial,
};

pub(super) const BITS: usize = 1600;
const WORDS: usize = BITS / 16;
const CHAINS: usize = 80;
const INDEX: usize = 2 * CHAINS;
const AUX: usize = INDEX + 32;
const TAG: usize = AUX + CARRIES;
const ID_BITS: usize = 7;
const TAG_BITS: usize = ID_BITS + 2;
const ACTIVE: usize = TAG + TAG_BITS * CHAINS;
const MERGE: usize = ACTIVE + 32;
const LINEAR: usize = MERGE + 32;
const OPEN: usize = LINEAR + 1;
const INPUT: usize = OPEN + CHAINS;
const OUTPUT: usize = INPUT + CHAINS;
const END: usize = OUTPUT + CHAINS;
const LEAF: usize = END + CHAINS;
const PARENT: usize = LEAF + 64;
const EXIT: usize = PARENT + 32;
const BRANCH: usize = EXIT + 32;
const OWNER: usize = BRANCH + 32;
const DEST: usize = OWNER + 4;
const VOTE: usize = DEST + 4;
const CHECKS: usize = CARRIES + 8;
const EQUATION_LOG: usize = 14;
// Ten independent 16-bit word weights and one marker, plus a 9-bit address point.
const DIGEST: usize = 10;
const LOCAL_CHALLENGES: usize = EQUATION_LOG + DIGEST + 1 + TAG_BITS;
// An independent digest compression and a point in (merge level, vote ordinal).
pub(super) const CHALLENGES: usize = LOCAL_CHALLENGES + DIGEST + 5 + 16;
pub(super) const MIX_LOG: usize = 11;
const _: () = assert!(VOTE + 2 * 13 <= 1 << MIX_LOG);

/// A bit read from the message digest, big-endian index or adder witness.
/// Each is a bit by the binary representation in the commitment.
fn control(i: usize) -> (usize, usize, usize) {
    if i < INDEX {
        // Four digits per byte, high digit first, low bit first within a digit.
        (1, 0, i ^ 6)
    } else if i < AUX {
        (0, 0, 120 * 8 + ((i - INDEX) ^ 24))
    } else if i < TAG {
        (0, 126, i - AUX)
    } else if i < ACTIVE {
        let offset = i - TAG;
        let j = offset % TAG_BITS;
        let bit = if j < ID_BITS {
            37 * 8 + j
        } else {
            41 * 8 + j - ID_BITS
        };
        (0, 1 + offset / TAG_BITS, bit)
    } else {
        (0, 127, 86 * 8 + i - ACTIVE)
    }
}

struct Term {
    state: usize,
    row: usize,
    word: usize,
    projection: usize,
    coefficient: F,
}

pub(super) struct Circuit {
    terms: Vec<Term>,
    bit_terms: Vec<(usize, usize, usize, F)>,
    marker: F,
    address: [F; TAG_BITS],
    chain_weights: Vec<F>,
    constant: F,
    parent_constants: [F; 32],
    levels: Vec<F>,
    checks: Vec<F>,
    pub(super) width: usize,
}

impl Circuit {
    pub(super) fn new(air: &XmssRelation, challenge: &[F], depth: usize) -> Self {
        let (challenge, path) = challenge.split_at(LOCAL_CHALLENGES);
        let (path_digest, coords) = path.split_at(DIGEST);
        let levels = eq_table_serial(&coords[..5]);
        let labels = coords[5..]
            .as_chunks::<4>()
            .0
            .iter()
            .map(|v| eq_table_serial(v))
            .collect::<Vec<_>>();
        let mut bit_terms = Vec::new();
        // Each ordinal is four one-hot nibbles in the authenticated public
        // leaf. Compressing each separately keeps the final product quartic.
        for n in 0..8 {
            for (k, &w) in labels[n % 4].iter().enumerate() {
                bit_terms.push((127, 94 * 8 + n * 16 + k, OWNER + n, w));
            }
        }
        let (equations, route) = challenge.split_at(EQUATION_LOG);
        let weights = eq_table_serial(equations);
        let (digest, rest) = route.split_at(DIGEST);
        let marker = rest[0];
        let address = rest[1..]
            .try_into()
            .expect("one coordinate per address bit");
        let chain_weights = eq_table_serial(&rest[1..1 + ID_BITS]);
        let mut terms = Vec::with_capacity(21000);
        let mut next = 0;
        let mut constant = F::ZERO;
        let mut parent_constants = [F::ZERO; 32];
        air.visit(|wire| {
            let mut coefficient = weights[next];
            next += 1;
            let projection = match wire.gate {
                XmssGate::Always => LINEAR,
                XmssGate::Endpoint(chain, word) => {
                    coefficient = digest[word];
                    END + chain
                }
                XmssGate::LeafSide(bit, side) => LEAF + 2 * bit + usize::from(side),
                XmssGate::VoteSide(bit, side) => VOTE + 2 * bit + usize::from(side),
                XmssGate::Parent(bit) => PARENT + bit,
                XmssGate::Exit(bit, word) => {
                    coefficient = path_digest[word];
                    EXIT + bit
                }
                XmssGate::Branch(bit, word) => {
                    coefficient = path_digest[word];
                    BRANCH + bit
                }
                XmssGate::Shifted(shift, word) => {
                    for bit in 0..16 {
                        let src = shift + ((word * 16 + bit) ^ 24);
                        if src < 32 {
                            bit_terms.push((
                                0,
                                120 * 8 + (src ^ 24),
                                PARENT + shift - 1,
                                coefficient.mul_base(F64(1 << bit)),
                            ));
                        }
                    }
                    PARENT + shift - 1
                }
            };
            if wire.constant != 0 {
                let value = coefficient.mul_base(F64(u64::from(wire.constant)));
                if projection == LINEAR {
                    constant += value;
                } else {
                    parent_constants[projection - PARENT] += value;
                }
            }
            for (output, row, word) in wire.terms.into_iter().flatten() {
                terms.push(Term {
                    state: usize::from(output),
                    row,
                    word,
                    projection,
                    coefficient,
                });
            }
        });
        for i in 0..CHAINS {
            // Only the low 7 and 2 bits in the big-endian address integers
            // are routed. Every other bit in both integers must be zero.
            for bit in (36 * 8..37 * 8)
                .chain([37 * 8 + 7])
                .chain(40 * 8..41 * 8)
                .chain(41 * 8 + 2..42 * 8)
            {
                bit_terms.push((1 + i, bit, LINEAR, weights[next]));
                next += 1;
            }
            for (word, &coefficient) in digest.iter().enumerate() {
                for (state, row, word, projection) in [
                    (0, 141 + i / 10, (i % 10) * DIGEST + word, OPEN + i),
                    (0, 1 + i, 21 + word, INPUT + i),
                    (1, 1 + i, word, OUTPUT + i),
                ] {
                    terms.push(Term {
                        state,
                        row,
                        word,
                        projection,
                        coefficient,
                    });
                }
            }
        }
        Self {
            terms,
            bit_terms,
            marker,
            address,
            chain_weights,
            constant,
            parent_constants,
            levels,
            checks: weights[next..next + CHECKS + CHAINS].to_vec(),
            width: VOTE + 2 * depth,
        }
    }

    /// Missing logical rows project to zero on both sides of the opening.
    #[cfg(feature = "prover")]
    pub(super) fn project(&self, states: [&[State]; 2]) -> Vec<F> {
        let mut p = vec![F::ZERO; self.width];
        for (i, v) in p[..LINEAR].iter_mut().enumerate() {
            let (state, row, bit) = control(i);
            *v = F::new((states[state][row][bit / 64] >> (bit % 64)) & 1, 0, 0);
        }
        for &(row, bit, projection, weight) in &self.bit_terms {
            if (states[0][row][bit / 64] >> (bit % 64)) & 1 != 0 {
                p[projection] += weight;
            }
        }
        for t in &self.terms {
            let lane = states[t.state][t.row][t.word / 4];
            let word = (lane >> (16 * (t.word % 4))) & 0xffff;
            p[t.projection] += t.coefficient.mul_base(F64(word));
        }
        p
    }

    /// Each carry-out is a committed bit, constrained to the majority of
    /// the two operands and the carry-in. A sum bit is just their XOR.
    /// Reconstructing it locally keeps every operand linear in witness bits,
    /// so the entire sum check remains quadratic at every level.
    fn codeword(&self, p: &[F]) -> F {
        let mut result = F::ZERO;
        let mut sums = [[F::ZERO; 8]; CHAINS];
        for (i, sum) in sums.iter_mut().enumerate() {
            sum[..2].copy_from_slice(&p[2 * i..2 * i + 2]);
        }
        let mut at = 0;
        for (count, width) in ADDERS {
            for i in 0..count / 2 {
                let (a, b) = (sums[2 * i], sums[2 * i + 1]);
                let mut carry = F::ZERO;
                for j in 0..width {
                    let next = p[AUX + at];
                    let pair = a[j] + b[j];
                    result += self.checks[at] * (next + a[j] * b[j] + pair * carry);
                    sums[i][j] = pair + carry;
                    carry = next;
                    at += 1;
                }
                // Only the last addition has width eight. Its inputs sum
                // to at most 80*3=240, so there is no ninth bit.
                if width < 8 {
                    sums[i][width] = carry;
                }
            }
            if count % 2 != 0 {
                sums[count / 2] = sums[count - 1];
            }
        }
        debug_assert_eq!(at, CARRIES);
        for (j, bit) in sums[0].into_iter().enumerate() {
            result += self.checks[CARRIES + j] * (bit + F::new((160 >> j) & 1, 0, 0));
        }
        result
    }

    /// Check all chains at a random address point. At (i,j) the incoming
    /// value is the opening at digit d_i or the preceding step's output.
    /// The outgoing value is a step input or the absorbed endpoint at j=3.
    ///
    /// The independent marker tracks parity even for zero digests. Starting
    /// at j=0, parity forces an odd number of rows for each j >= d_i below
    /// three. The integer target sum requires exactly 80 such rows and the
    /// trace contains exactly 80. Thus each required address occurs once,
    /// with no room for duplicates or out-of-range IDs. The ten digest
    /// coefficients then equate the two values at every required address.
    fn routes(&self, p: &[F]) -> F {
        let [a, b] = [self.address[ID_BITS], self.address[ID_BITS + 1]];
        let step = |lo: F, hi: F| (F::ONE + a + lo) * (F::ONE + b + hi);
        let mut sum = F::ZERO;
        for i in 0..CHAINS {
            let digit = step(p[2 * i], p[2 * i + 1]);
            sum += self.chain_weights[i]
                * (digit * (self.marker + p[OPEN + i]) + a * b * (self.marker + p[END + i]));

            let tag = &p[TAG + i * TAG_BITS..][..TAG_BITS];
            let mut chain = F::ONE;
            for (&bit, &r) in tag[..ID_BITS].iter().zip(&self.address) {
                chain *= F::ONE + bit + r;
            }
            let (lo, hi) = (tag[ID_BITS], tag[ID_BITS + 1]);
            // Steps are 0, 1 or 2. Incrementing toggles the low bit and
            // carries it to the high bit. The last equation excludes 3.
            sum += chain
                * (step(lo, hi) * (self.marker + p[INPUT + i])
                    + step(F::ONE + lo, hi + lo) * (self.marker + p[OUTPUT + i]));
            sum += self.checks[CHECKS + i] * lo * hi;
        }
        sum
    }

    /// One scalar constraint per vote after random linear combination.
    pub(super) fn evaluate(&self, p: &[F], ordinal: &[F]) -> F {
        let mut result = p[LINEAR] + self.constant + self.codeword(p) + self.routes(p);
        for i in 0..32 {
            let bit = p[INDEX + i];
            let left = p[LEAF + 2 * i];
            result += p[ACTIVE + i]
                * (p[PARENT + i]
                    + self.parent_constants[i]
                    + left
                    + bit * (left + p[LEAF + 2 * i + 1]));
        }
        for (i, &bit) in ordinal.iter().enumerate() {
            let left = p[VOTE + 2 * i];
            result += left + bit * (left + p[VOTE + 2 * i + 1]);
        }
        result
    }

    /// In the sum over all real votes, each (receiver, level) has exactly
    /// one retiring output and one right child. Their coefficients match
    /// and the two digests cancel in characteristic two. The trusted plan
    /// makes the active bits a nonempty prefix, with no exit at the root.
    pub(super) fn merges(&self, p: &[F]) -> F {
        let mut incoming = F::ZERO;
        let mut outgoing = F::ZERO;
        for i in 0..32 {
            incoming += self.levels[i] * p[MERGE + i] * p[BRANCH + i];
            if i > 0 {
                let exit = p[ACTIVE + i - 1] + p[ACTIVE + i];
                outgoing += self.levels[i] * exit * p[EXIT + i - 1];
            }
        }
        let label = |start| p[start..start + 4].iter().fold(F::ONE, |v, &w| v * w);
        label(OWNER) * incoming + label(DEST) * outgoing
    }

    /// Transpose the same linear map. The prover needs every slot. The
    /// verifier folds directly to one slot point before expanding words,
    /// so it never constructs a dense matrix of input or output bits.
    pub(super) fn weights(&self, mix: &[F], slots: Option<&[F]>) -> [Vec<F>; 2] {
        let n = if slots.is_some() { 1 } else { LOCAL };
        let mut words = [vec![F::ZERO; n * WORDS], vec![F::ZERO; n * WORDS]];
        let locate = |row: usize, w: F| match slots {
            Some(eq) => (0, w * eq[row]),
            None => (row, w),
        };
        for t in &self.terms {
            let (row, w) = locate(t.row, mix[t.projection] * t.coefficient);
            words[t.state][row * WORDS + t.word] += w;
        }
        let mut bits = words.map(|v| {
            v.into_iter()
                .flat_map(|w| (0..16).map(move |bit| w.mul_base(F64(1 << bit))))
                .collect::<Vec<_>>()
        });
        for &(row, bit, projection, weight) in &self.bit_terms {
            let (r, w) = locate(row, weight * mix[projection]);
            bits[0][r * BITS + bit] += w;
        }
        for (i, &coefficient) in mix[..LINEAR].iter().enumerate() {
            let (state, row, bit) = control(i);
            let (row, w) = locate(row, coefficient);
            bits[state][row * BITS + bit] += w;
        }
        bits
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{fixture::generate, stark::witness};
    use primitives::hash::keccak_f;

    #[test]
    fn compressed_circuit_matches_every_signer_and_rejects_a_false_carry() {
        let (batch, signatures) = generate(7, 4);
        let (statement, input) = witness::inputs(&batch, &signatures).unwrap();
        let air = XmssRelation::new(statement.count, statement.root).unwrap();
        let challenges = std::array::from_fn::<_, CHALLENGES, _>(|i| F::new(i as u64 + 2, 3, 4));
        let circuit = Circuit::new(&air, &challenges, 5);
        let mut merges = F::ZERO;
        let mut exits = 0;
        for (v, x) in input.as_chunks::<LOCAL>().0.iter().enumerate() {
            let mut y = x.to_vec();
            y.iter_mut().for_each(keccak_f);
            let mut p = circuit.project([x, &y]);
            let bits = std::array::from_fn::<_, 5, _>(|i| F::new(((v >> i) & 1) as u64, 0, 0));
            assert_eq!(circuit.evaluate(&p, &bits), F::ZERO, "vote {v}");
            let term = circuit.merges(&p);
            merges += term;
            if let Some(i) = (1..32).find(|&i| p[ACTIVE + i] == F::ZERO) {
                exits += 1;
                for pos in [EXIT + i - 1, DEST] {
                    p[pos] += F::ONE;
                    assert_ne!(circuit.merges(&p), term);
                    p[pos] += F::ONE;
                }
            }
            for i in 0..32 {
                if p[MERGE + i] == F::ONE {
                    p[BRANCH + i] += F::ONE;
                    assert_ne!(circuit.merges(&p), term);
                    p[BRANCH + i] += F::ONE;
                }
            }
            p[AUX + 8] += F::ONE;
            assert_ne!(circuit.evaluate(&p, &bits), F::ZERO);
        }
        assert!(exits > 0);
        assert_eq!(merges, F::ZERO);
    }

    #[test]
    fn integer_sum_is_constrained_even_with_correct_additions() {
        let air = XmssRelation::new(5376, [0; 32]).unwrap();
        // Use independent transcript coordinates as the verifier does. Repeating
        // one field element gives equal weights to many different bit checks.
        let mut transcript = fiat_shamir_prover::ProverState::from_label(b"xmss-codeword-test");
        let c = Circuit::new(&air, &transcript.sample_vec(CHALLENGES), 13);
        let mut p = vec![F::ZERO; c.width];
        // All zero digits and carries add correctly to zero, not 160.
        assert_ne!(c.codeword(&p), F::ZERO);
        for i in 0..CHAINS {
            p[2 * i + 1] = F::ONE;
        }
        let aux = witness::additions(&[2; CHAINS]);
        for i in 0..CARRIES {
            p[AUX + i] = F::new((aux[i / 64] >> (i % 64)) & 1, 0, 0);
        }
        assert_eq!(c.codeword(&p), F::ZERO);
        for bit in &mut p[AUX..TAG] {
            *bit += F::ONE;
        }
        assert_ne!(c.codeword(&p), F::ZERO);
    }

    #[test]
    fn routing_requires_each_active_address_and_value_exactly_once() {
        let air = XmssRelation::new(3, [0; 32]).unwrap();
        let mut tr = fiat_shamir_prover::ProverState::from_label(b"xmss-routing-test");
        let c = Circuit::new(&air, &tr.sample_vec(CHALLENGES), 2);
        let mut p = vec![F::ZERO; c.width];
        // With all digits two, every chain needs just step two. All values
        // are zero, so only the independent marker detects a missing row.
        for i in 0..CHAINS {
            p[2 * i + 1] = F::ONE;
            let start = TAG + i * TAG_BITS;
            for j in 0..ID_BITS {
                p[start + j] = F::new(((i >> j) & 1) as u64, 0, 0);
            }
            p[start + ID_BITS + 1] = F::ONE;
        }
        assert_eq!(c.routes(&p), F::ZERO);
        for pos in [
            TAG,
            TAG + ID_BITS,
            TAG + ID_BITS + 1,
            OPEN,
            INPUT,
            OUTPUT,
            END,
        ] {
            p[pos] += F::ONE;
            assert_ne!(c.routes(&p), F::ZERO);
            p[pos] += F::ONE;
        }
    }
}
