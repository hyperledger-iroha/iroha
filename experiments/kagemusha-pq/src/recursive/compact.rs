//! Canonical Norito projection of an active proof. Derive the queries
//! from the original transcript, restore the exact backend proof, and hand
//! it to the same cyclic verifier as a locally produced proof.

use super::{Config, F, Proof, Verifier, WIDTH, codec};
use crate::{
    auth::Domain,
    digest_bytes,
    grant::decode_digest,
    history::{COUNT, EVENTS, WALLETS},
    multiproof,
    relation::{BOOT, Digest, LOAD, RECEIVE, REDEEM, SEND, Statement, credit_tag, event_digest},
    wire,
};
use anyhow::{Context, Result, ensure};
use norito::{DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize};
use plonky2::{
    field::{
        extension::{Extendable, FieldExtension},
        types::{Field, PrimeField64},
    },
    fri::verifier::fri_verify_proof_of_work,
    hash::hash_types::NUM_HASH_OUT_ELTS,
    util::serialization::Write,
};
use rayon::prelude::*;

mod quotient;

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::CompactProofV1")]
struct CompactProofV1 {
    version: u8,
    transcript: Vec<u8>,
    occupied: u32,
    heads: Vec<u8>,
    openings: Vec<u8>,
}

const HEAD_BYTES: usize = 32;
// The end of the compact transcript is root || slot:2,seq:3,op:3 || tag.
const STATEMENT_BYTES: usize = HEAD_BYTES + 1 + HEAD_BYTES;
const _: () = assert!(WALLETS == 4 && EVENTS == 8 && COUNT == u32::BITS as usize);
type E = <F as Extendable<2>>::Extension;

/// Information known independently of the incoming transfer. A credit is
/// always decoded against its verified debit and the original signed quote.
#[derive(Clone, Copy)]
pub(crate) enum Transfer<'a> {
    Payment {
        root: Digest,
        sender: u32,
        tag: Digest,
    },
    Credit {
        sent: &'a Statement,
        recipient: u32,
        opening: Digest,
    },
}

struct Projection {
    suffix: [u8; STATEMENT_BYTES],
    inherited: [Digest; COUNT],
}

impl Transfer<'_> {
    pub(crate) fn domain(self) -> Domain {
        match self {
            Self::Payment { .. } => Domain::Payment,
            Self::Credit { .. } => Domain::Credit,
        }
    }

    // The mask names *all* occupied heads, including those transmitted in
    // the parent. Its active row gives the sequence without an extra byte.
    fn projection(self, occupied: u32) -> Result<Projection> {
        let (root, slot, op, tag) = match self {
            Self::Payment { root, sender, tag } => (root, sender, SEND, tag),
            Self::Credit {
                sent, recipient, ..
            } => {
                ensure!(
                    sent.op == SEND && sent.slot != recipient,
                    "invalid credit parent"
                );
                (sent.root, recipient, RECEIVE, credit_tag(sent))
            }
        };
        let row = *occupied
            .to_le_bytes()
            .get(slot as usize)
            .context("unknown transfer owner")?;
        let n = row.trailing_ones() as usize;
        ensure!(
            (2..EVENTS).contains(&n) && row.count_ones() as usize == n,
            "invalid transfer position"
        );
        let seq = n - 1;
        let mut suffix = [0; STATEMENT_BYTES];
        suffix[..HEAD_BYTES].copy_from_slice(&digest_bytes(root));
        suffix[HEAD_BYTES] = (slot as u8) << 6 | (seq as u8) << 3 | op as u8;
        suffix[HEAD_BYTES + 1..].copy_from_slice(&digest_bytes(tag));
        let mut inherited = [Digest::ZERO; COUNT];
        if let Self::Credit { sent, opening, .. } = self {
            inherited = sent.history;
            let index = slot as usize * EVENTS + seq;
            ensure!(
                opening != Digest::ZERO
                    && inherited[index] == Digest::ZERO
                    && (inherited[index - 1] == Digest::ZERO || inherited[index - 1] == opening),
                "conflicting credit predecessor"
            );
            // The quote and the debit may both supply this exact head.
            inherited[index - 1] = opening;
            for (i, &head) in inherited.iter().enumerate() {
                ensure!(
                    head == Digest::ZERO || occupied & (1 << i) != 0,
                    "missing inherited head"
                );
            }
        }
        Ok(Projection { suffix, inherited })
    }

    /// Project a complete signed CompactProofV1 into the bounded transfer
    /// frame. The active head is always new, so the head vector is nonempty.
    pub(crate) fn pack(self, proof: &[u8], signature: &[u8]) -> Result<Vec<u8>> {
        let n = proof.len();
        let limits = DecodeLimits::new(n, n, n, 4 * n + 4096, 8);
        let full: CompactProofV1 = norito::decode_canonical_with_limits(proof, limits)?;
        let projection = self.projection(full.occupied)?;
        ensure!(
            full.version == 1 && full.transcript.ends_with(&projection.suffix),
            "transfer statement mismatch"
        );
        full.statement()?;
        let mut heads = Vec::with_capacity(full.heads.len());
        let mut chunks = full.heads.as_chunks::<HEAD_BYTES>().0.iter();
        for (i, &inherited) in projection.inherited.iter().enumerate() {
            if full.occupied & (1 << i) != 0 {
                let head = chunks.next().context("missing transfer head")?;
                if inherited == Digest::ZERO {
                    heads.extend_from_slice(head);
                } else {
                    ensure!(*head == digest_bytes(inherited), "divergent inherited head");
                }
            }
        }
        let mut transcript = full.transcript;
        transcript.truncate(transcript.len() - STATEMENT_BYTES);
        wire::TransferFrameV1::pack(
            self.domain(),
            full.occupied,
            transcript,
            heads,
            full.openings,
            signature,
        )
    }

    /// Restore the exact signing input before ML-DSA verification. This
    /// parses public words only. No columns, FRI queries or recursive
    /// verifier are evaluated until after authentication succeeds.
    pub(crate) fn unpack(
        self,
        bytes: &[u8],
        limit: usize,
    ) -> Result<(Vec<u8>, Statement, Vec<u8>)> {
        let wire::TransferFrameV1 {
            mut transcript,
            occupied,
            heads,
            openings,
            signature,
            ..
        } = wire::TransferFrameV1::unpack(self.domain(), bytes, limit)?;
        ensure!(
            transcript.len() + openings.len() + STATEMENT_BYTES <= limit,
            "oversized transfer proof"
        );
        let projection = self.projection(occupied)?;
        let (chunks, tail) = heads.as_chunks::<HEAD_BYTES>();
        ensure!(tail.is_empty(), "partial transfer head");
        let mut chunks = chunks.iter();
        let mut restored = Vec::with_capacity(occupied.count_ones() as usize * HEAD_BYTES);
        for (i, &inherited) in projection.inherited.iter().enumerate() {
            if occupied & (1 << i) != 0 {
                if inherited == Digest::ZERO {
                    restored.extend_from_slice(chunks.next().context("missing transfer head")?);
                } else {
                    restored.extend_from_slice(&digest_bytes(inherited));
                }
            }
        }
        ensure!(chunks.next().is_none(), "redundant transfer head");
        transcript.extend_from_slice(&projection.suffix);
        let full = CompactProofV1 {
            version: 1,
            transcript,
            occupied,
            heads: restored,
            openings,
        };
        let statement = Statement::parse(&full.statement()?)?;
        let proof = norito::encode_canonical(&full)?;
        ensure!(proof.len() <= limit, "oversized reconstructed proof");
        ensure!(
            self.pack(&proof, &signature)? == bytes,
            "noncanonical transfer"
        );
        Ok((proof, statement, signature.to_vec()))
    }
}

impl CompactProofV1 {
    // The history contains the current head as well as the predecessor
    // needed to derive the event. Reject any inconsistent local projection.
    fn project(mut transcript: Vec<u8>, inputs: &[F], openings: Vec<u8>) -> Result<Self> {
        ensure!(inputs.len() == WIDTH, "wrong statement width");
        let s = Statement::parse(inputs)?;
        ensure!(
            s.slot < WALLETS as u32 && s.seq < EVENTS as u32 && s.op <= REDEEM,
            "statement field out of range"
        );
        transcript.extend_from_slice(&digest_bytes(s.root));
        transcript.push(((s.slot << 6) | (s.seq << 3) | s.op) as u8);
        transcript.extend_from_slice(&digest_bytes(s.tag));
        let mut occupied = 0;
        let mut heads = Vec::new();
        for (i, head) in s.history.into_iter().enumerate() {
            if head != Digest::ZERO {
                occupied |= 1u32 << i;
                heads.extend_from_slice(&digest_bytes(head));
            }
        }
        let wire = Self {
            version: 1,
            transcript,
            occupied,
            heads,
            openings,
        };
        ensure!(wire.statement()? == inputs, "inconsistent public statement");
        Ok(wire)
    }

    // Restore the exact original public words before any Fiat-Shamir draw.
    fn statement(&self) -> Result<Vec<F>> {
        let suffix = self
            .transcript
            .last_chunk::<STATEMENT_BYTES>()
            .context("truncated statement")?;
        let root = decode_digest(suffix[..HEAD_BYTES].try_into()?)?;
        let code = suffix[HEAD_BYTES];
        let tag = decode_digest(suffix[HEAD_BYTES + 1..].try_into()?)?;
        let slot = usize::from(code >> 6);
        let seq = usize::from((code >> 3) & 7);
        let op = u32::from(code & 7);
        ensure!(
            op <= REDEEM
                && (op == BOOT) == (seq == 0)
                && (op != LOAD || seq == 1)
                && (op == REDEEM || seq + 1 < EVENTS),
            "invalid event position"
        );
        ensure!(
            self.heads.len() == HEAD_BYTES * self.occupied.count_ones() as usize,
            "invalid history projection"
        );
        // A history is a prefix per wallet. The active prefix ends at seq.
        for (i, mask) in self.occupied.to_le_bytes().into_iter().enumerate() {
            let n = mask.trailing_ones();
            ensure!(
                n == mask.count_ones() && (i != slot || n as usize == seq + 1),
                "invalid history prefix"
            );
        }
        let mut heads = self.heads.as_chunks::<HEAD_BYTES>().0.iter();
        let mut history = [Digest::ZERO; COUNT];
        for (i, head) in history.iter_mut().enumerate() {
            if self.occupied & (1u32 << i) != 0 {
                *head = decode_digest(heads.next().context("missing occupied head")?)?;
                ensure!(*head != Digest::ZERO, "noncanonical empty head");
            }
        }
        let index = slot * EVENTS + seq;
        let prev = if seq == 0 {
            Digest::ZERO
        } else {
            history[index - 1]
        };
        let event = event_digest(prev, op, tag);
        let mut words = Vec::with_capacity(WIDTH);
        words.extend(root.elements);
        words.extend([
            F::from_canonical_usize(slot),
            F::from_canonical_usize(seq),
            F::from_canonical_u32(op),
        ]);
        for digest in [history[index], tag, event].into_iter().chain(history) {
            words.extend(digest.elements);
        }
        Ok(words)
    }
}

// This private wire profile has 22 queries on a 2^21-point domain.
// Index hints replace three 32-byte caps. They are never authoritative.
// Pack in transcript order including repetitions, least significant bit
// first, then the all-rows salt predicate and one required zero bit.
const POSITIONS: usize = 22;
const DEPTH: usize = 21;
const FOLD_ROOT_BYTES: usize = 3 * NUM_HASH_OUT_ELTS * 8;
const FINAL_BYTES: usize = 8 * 16;
const HINT_BYTES: usize = (POSITIONS * DEPTH + 1).div_ceil(8);
const PAIRED: u8 = 1 << (POSITIONS * DEPTH % 8);

fn pack_hints(indices: &[usize], paired: bool) -> Result<[u8; HINT_BYTES]> {
    ensure!(indices.len() == POSITIONS, "wrong private query count");
    let mut bytes = [0; HINT_BYTES];
    for (i, &index) in indices.iter().enumerate() {
        ensure!(index < 1 << DEPTH, "private query out of range");
        for bit in 0..DEPTH {
            let pos = i * DEPTH + bit;
            bytes[pos / 8] |= (((index >> bit) & 1) as u8) << (pos % 8);
        }
    }
    if paired {
        bytes[HINT_BYTES - 1] |= PAIRED;
    }
    Ok(bytes)
}

fn unpack_hints(bytes: &[u8; HINT_BYTES]) -> Result<([usize; POSITIONS], bool)> {
    let indices = std::array::from_fn(|i| {
        let mut index = 0;
        for bit in 0..DEPTH {
            let pos = i * DEPTH + bit;
            index |= usize::from((bytes[pos / 8] >> (pos % 8)) & 1) << bit;
        }
        index
    });
    let paired = bytes[HINT_BYTES - 1] & PAIRED != 0;
    ensure!(
        pack_hints(&indices, paired)? == *bytes,
        "noncanonical private query hints"
    );
    Ok((indices, paired))
}

// Lower bound before any public-cache access. All three private oracles
// share a binary tree shape. At each level the occupied parents have
// exactly twice as many child slots. Each unoccupied slot costs one hash.
fn initial_bytes(indices: &[usize; POSITIONS], row_words: usize) -> usize {
    let mut nodes = indices.to_vec();
    nodes.sort_unstable();
    nodes.dedup();
    let rows = nodes.len();
    let mut siblings = 0;
    for _ in 0..DEPTH {
        let children = nodes.len();
        nodes.iter_mut().for_each(|i| *i >>= 1);
        nodes.dedup();
        siblings += 2 * nodes.len() - children;
    }
    rows * row_words * 8 + siblings * 3 * HEAD_BYTES
}

struct Layout {
    wires_start: usize,
    prefix: usize,
    queries: usize,
    // Offset of the fixed eight-byte public input count in a raw proof.
    proof_end: usize,
}

impl Layout {
    // The last PLONK claims before the fold caps are two groups of eight
    // quotient evaluations. Retain only Q_1 through Q_7 in each group.
    fn claims(&self) -> impl Iterator<Item = std::ops::Range<usize>> {
        let stride = 16 * quotient::CHUNKS;
        let start = self.prefix - FOLD_ROOT_BYTES - quotient::GROUPS * stride;
        std::iter::once(self.wires_start..start).chain((0..quotient::GROUPS).map(move |i| {
            let offset = start + i * stride;
            offset + 16..offset + stride
        }))
    }
}

impl Verifier {
    // Pinned backend order: caps and PLONK openings, queries, final polynomial,
    // grinding witness, PI count, statement prefix, history and verifier words.
    fn layout(&self) -> Result<Layout> {
        let params = &self.data.common.fri_params;
        ensure!(
            params.config.cap_height == 0
                && params.lde_bits() == DEPTH
                && params.reduction_arity_bits == [4, 4, 4]
                && params.degree_bits == 15
                && params.config.num_query_rounds == POSITIONS
                && params.leaf_hiding,
            "unexpected private opening profile"
        );
        let fri = &self.base.proof.opening_proof;
        ensure!(
            fri.commit_phase_merkle_caps.len() == 3
                && fri
                    .commit_phase_merkle_caps
                    .iter()
                    .all(|cap| cap.len() == 1)
                && fri.final_poly.coeffs.len() == 8,
            "unexpected FRI transcript shape"
        );
        let mut rows = Vec::new();
        rows.write_fri_query_rounds::<F, Config, 2>(&fri.query_round_proofs)
            .map_err(anyhow::Error::msg)?;
        let n = self.data.common.num_public_inputs;
        ensure!(
            n >= WIDTH && n == self.base.public_inputs.len(),
            "wrong local proof geometry"
        );
        let tail = 16 * fri.final_poly.coeffs.len() + 16 + 8 * n;
        let prefix = self
            .length
            .checked_sub(tail + rows.len())
            .context("invalid local proof layout")?;
        // The three PLONK caps precede the constant and sigma evaluations.
        // These quadratic-extension words are public functions of zeta.
        let caps_end =
            3 * 8 * NUM_HASH_OUT_ELTS * self.data.verifier_only.constants_sigmas_cap.len();
        let wires_start = caps_end + 16 * self.data.common.sigmas_range().end;
        let common = &self.data.common;
        let quotients = quotient::GROUPS * quotient::CHUNKS;
        ensure!(
            common.config.num_challenges == quotient::GROUPS
                && common.quotient_degree_factor == quotient::CHUNKS
                && common.num_lookup_polys == 0
                && common.num_lookup_selectors == 0
                && common.luts.is_empty()
                && self.base.proof.openings.quotient_polys.len() == quotients
                && wires_start + 16 * quotients + FOLD_ROOT_BYTES <= prefix,
            "invalid local opening layout"
        );
        Ok(Layout {
            wires_start,
            prefix,
            queries: rows.len(),
            proof_end: self.length - 8 * (1 + n),
        })
    }

    // qp-plonky2 draws zeta *before* observing PLONK openings. Discard all
    // subsequent challenges from this pass. Only the full restored transcript
    // may determine proof of work and query positions.
    fn restore_evaluations(&self, p: &mut Proof) -> Result<()> {
        let common = &self.data.common;
        let public_hash = p.get_public_inputs_hash();
        let challenges =
            p.get_challenges(public_hash, &self.data.verifier_only.circuit_digest, common)?;
        let zeta = challenges.plonk_zeta;
        let oracle = self.public_oracle()?;
        // Share one vector [1, zeta, ...] across the columns. This avoids
        // allocating a degree-sized extension polynomial for every column.
        let powers: Vec<_> = zeta.powers().take(common.degree()).collect();
        let values: Vec<_> = oracle
            .polynomials
            .par_iter()
            .map(|poly| {
                poly.coeffs
                    .iter()
                    .zip(&powers)
                    .map(|(&c, x)| FieldExtension::<2>::scalar_mul(x, c))
                    .sum::<E>()
            })
            .collect();
        let openings = &mut p.proof.openings;
        openings
            .constants
            .copy_from_slice(&values[common.constants_range()]);
        openings
            .plonk_sigmas
            .copy_from_slice(&values[common.sigmas_range()]);
        quotient::complete(common, openings, &challenges, public_hash)
    }

    fn verifier_words(&self) -> Vec<u8> {
        let vk = &self.data.verifier_only;
        vk.circuit_digest
            .elements
            .into_iter()
            .chain(
                vk.constants_sigmas_cap
                    .0
                    .iter()
                    .flat_map(|hash| hash.elements),
            )
            .flat_map(|x| x.to_canonical_u64().to_le_bytes())
            .collect()
    }

    fn queries(&self, p: &Proof) -> Result<(Vec<usize>, Vec<E>)> {
        let common = &self.data.common;
        let challenges = p.get_challenges(
            p.get_public_inputs_hash(),
            &self.data.verifier_only.circuit_digest,
            common,
        )?;
        fri_verify_proof_of_work::<F, 2>(
            challenges.fri_challenges.fri_pow_response,
            &common.config.fri_config,
        )?;
        // Exclude degenerate openings before verifier division. Both
        // zeta and zeta times a trace root share these subgroup memberships.
        let z = challenges.plonk_zeta;
        let bits = common.fri_params.lde_bits();
        ensure!(
            z != E::ZERO
                && challenges.fri_challenges.fri_alpha != E::ZERO
                && z.exp_power_of_2(common.degree_bits()) != E::ONE
                && z.exp_power_of_2(bits)
                    != <E as FieldExtension<2>>::from_basefield(
                        F::coset_shift().exp_power_of_2(bits)
                    ),
            "singular evaluation point"
        );
        let fri = challenges.fri_challenges;
        Ok((fri.fri_query_indices, fri.fri_betas))
    }

    /// Only locally produced and verified proofs are encoded.
    pub(crate) fn compact(&self, p: &Proof) -> Result<Vec<u8>> {
        let l = self.layout()?;
        let raw = p.to_bytes();
        ensure!(
            p.public_inputs.len() == self.data.common.num_public_inputs
                && raw.len() == self.length
                && raw.ends_with(&self.verifier_words()),
            "wrong active proof"
        );
        let (indices, betas) = self.queries(p)?;
        let (paired, openings) = multiproof::encode(p, &indices, &self.data.common, &betas)?;
        let mut transcript = pack_hints(&indices, paired)?.to_vec();
        for range in l.claims() {
            transcript.extend_from_slice(&raw[range]);
        }
        let skip = if multiproof::rebuild_final(&self.data.common, &indices) {
            FINAL_BYTES
        } else {
            0
        };
        transcript.extend_from_slice(&raw[l.prefix + l.queries + skip..l.proof_end]);
        let wire = CompactProofV1::project(transcript, &p.public_inputs[..WIDTH], openings)?;
        let bytes = norito::encode_canonical(&wire)?;
        ensure!(bytes.len() <= self.length, "compact proof exceeds bound");
        Ok(bytes)
    }

    pub(super) fn expand(&self, bytes: &[u8]) -> Result<Proof> {
        ensure!(
            (1..=self.length).contains(&bytes.len()),
            "compact proof length"
        );
        let n = bytes.len();
        let limits = DecodeLimits::new(n, n, n, 4 * n + 4096, 8);
        let wire: CompactProofV1 = norito::decode_canonical_with_limits(bytes, limits)?;
        let l = self.layout()?;
        let (hints, body) = wire
            .transcript
            .split_first_chunk::<HINT_BYTES>()
            .context("missing query positions")?;
        let (indices, paired) = unpack_hints(hints)?;
        let skip = if multiproof::rebuild_final(&self.data.common, &indices) {
            FINAL_BYTES
        } else {
            0
        };
        let suffix_start = l.prefix + l.queries + skip;
        let claims_len: usize = l.claims().map(|range| range.len()).sum();
        ensure!(
            wire.version == 1
                && body.len() == claims_len + (l.proof_end - suffix_start) + STATEMENT_BYTES,
            "invalid compact transcript"
        );
        let statement = wire.statement()?;

        // The pinned template fixes every dimension before reading the
        // sparse openings. Its placeholder roots never select any challenge.
        let mut raw = self.base.to_bytes();
        let (mut values, suffix) = body[..body.len() - STATEMENT_BYTES].split_at(claims_len);
        let rows = &self
            .base
            .proof
            .opening_proof
            .query_round_proofs
            .first()
            .context("missing query template")?
            .initial_trees_proof
            .evals_proofs;
        let width = rows.iter().skip(1).map(|(row, _)| row.len()).sum::<usize>();
        let omitted = if paired {
            2 * plonky2::fri::oracle::SALT_SIZE
        } else {
            0
        };
        let row_words = width
            .checked_sub(omitted)
            .context("invalid private row template")?;
        ensure!(
            wire.openings.len().is_multiple_of(8)
                && wire.openings.len() >= initial_bytes(&indices, row_words),
            "truncated or misaligned private openings"
        );
        for range in l.claims() {
            let (part, rest) = values.split_at(range.len());
            raw[range].copy_from_slice(part);
            values = rest;
        }
        raw[suffix_start..l.proof_end].copy_from_slice(suffix);
        // Retain only the independently pinned template's public count.
        raw.truncate(l.proof_end + 8);
        raw.write_field_vec(&statement)
            .map_err(anyhow::Error::msg)?;
        raw.extend_from_slice(&self.verifier_words());
        let mut p = codec::decode(&raw, &self.data.common, &self.base)?;
        // The hints address fixed data and a bounded sparse reconstruction.
        // finish() must replay and compare every position before decompression.
        self.restore_fixed(&mut p, &indices)?;
        let mut input = wire.openings.as_slice();
        let compressed =
            multiproof::restore_roots(&mut p, &indices, &self.data.common, paired, &mut input)?;
        self.restore_evaluations(&mut p)?;
        multiproof::finish(
            &mut p,
            compressed,
            &self.data.common,
            self.data.verifier_only.circuit_digest,
            input,
        )?;
        ensure!(self.compact(&p)? == bytes, "noncanonical compact proof");
        Ok(p)
    }
}

#[cfg(test)]
pub(crate) fn test_transport(verifier: &Verifier, p: &Proof) -> Result<Vec<u8>> {
    // Even with an updated outer file digest, an attacker cannot attach
    // different constants to the pinned circuit or exchange the two roles.
    let active = &verifier.data.verifier_only;
    let mut altered = active.clone();
    altered.constants_sigmas_cap.0[0].elements[0] += F::ONE;
    assert!(super::setup::check_role(&altered, 1, &verifier.data.common).is_err());
    assert!(super::setup::check_role(active, 0, &verifier.data.common).is_err());
    verifier.prepare_public_columns()?;
    let good = verifier.compact(p)?;
    let (restored, _) = verifier.read(&good)?;
    assert_eq!(restored.to_bytes(), p.to_bytes());
    assert!(good.len() < verifier.proof_bytes());
    assert!(verifier.read(&p.to_bytes()).is_err());
    assert!(verifier.read(&good[..good.len() - 1]).is_err());
    let mut extra = good.clone();
    extra.push(0);
    assert!(verifier.read(&extra).is_err());
    let mut wrong = p.clone();
    wrong.public_inputs[WIDTH] += F::ONE;
    assert!(verifier.compact(&wrong).is_err());
    let parse = || norito::decode_canonical::<CompactProofV1>(&good);
    let reject = |v: &CompactProofV1| -> Result<()> {
        assert!(verifier.read(&norito::encode_canonical(v)?).is_err());
        Ok(())
    };
    let layout = verifier.layout()?;
    let raw = p.to_bytes();
    let mut frame = parse()?;
    let omitted = 16 * (p.proof.openings.constants.len() + p.proof.openings.plonk_sigmas.len());
    let caps_end = 3 * HEAD_BYTES;
    assert_eq!(layout.wires_start - caps_end, omitted);
    let (indices, _) = verifier.queries(p)?;
    let skip = if multiproof::rebuild_final(&verifier.data.common, &indices) {
        FINAL_BYTES
    } else {
        0
    };
    assert_eq!(
        frame.transcript.len() + caps_end - HINT_BYTES
            + omitted
            + 32
            + layout.queries
            + FOLD_ROOT_BYTES
            + skip,
        layout.proof_end + STATEMENT_BYTES
    );
    assert_eq!(8 * (1 + WIDTH - 4 * COUNT) - STATEMENT_BYTES, 95);
    assert_eq!(frame.statement()?, p.public_inputs[..WIDTH]);
    // Reintroducing the original count and expanded statement would make
    // the same proof representable twice. Require the compact form.
    let start = frame.transcript.len() - STATEMENT_BYTES;
    let roots_at = HINT_BYTES + layout.claims().map(|range| range.len()).sum::<usize>();
    // Even correct Q_0(zeta) claims must never have explicit encodings.
    // A change to a retained coefficient must fail full verification.
    let end = layout.prefix - FOLD_ROOT_BYTES;
    let stride = 16 * quotient::CHUNKS;
    for i in 1..=quotient::GROUPS {
        let at = roots_at - i * (stride - 16);
        let original = end - i * stride;
        let mut redundant = parse()?;
        redundant
            .transcript
            .splice(at..at, raw[original..original + 16].iter().copied());
        reject(&redundant)?;
        let mut changed = parse()?;
        changed.transcript[at] ^= 1;
        reject(&changed)?;
    }
    let mut roots = parse()?;
    roots.transcript.splice(
        roots_at..roots_at,
        raw[layout.prefix - FOLD_ROOT_BYTES..layout.prefix]
            .iter()
            .copied(),
    );
    reject(&roots)?;
    if skip != 0 {
        let mut coeffs = parse()?;
        let offset = layout.prefix + layout.queries;
        coeffs.transcript.splice(
            roots_at..roots_at,
            raw[offset..offset + skip].iter().copied(),
        );
        reject(&coeffs)?;
    }
    let mut explicit = parse()?;
    explicit.transcript.truncate(start);
    explicit
        .transcript
        .extend_from_slice(&raw[layout.proof_end..layout.proof_end + 8 * (1 + WIDTH - 4 * COUNT)]);
    reject(&explicit)?;
    let mut bad_code = parse()?;
    bad_code.transcript[start + HEAD_BYTES] |= 7;
    reject(&bad_code)?;
    let mut bad_tag = parse()?;
    bad_tag.transcript[start + HEAD_BYTES + 1] ^= 1;
    reject(&bad_tag)?;
    // An explicit copy of the omitted evaluations, even the correct ones,
    // must never be accepted as a second encoding.
    frame.transcript.splice(
        HINT_BYTES..HINT_BYTES,
        raw[caps_end..layout.wires_start].iter().copied(),
    );
    reject(&frame)?;
    let mut frame = parse()?;
    frame.transcript[HINT_BYTES] ^= 1;
    reject(&frame)?;
    let mut frame = parse()?;
    frame.transcript[0] ^= 1;
    reject(&frame)?;
    for bit in [PAIRED, 128] {
        let mut frame = parse()?;
        frame.transcript[HINT_BYTES - 1] ^= bit;
        reject(&frame)?;
    }
    let mut frame = parse()?;
    frame.openings[8 * verifier.data.common.config.num_wires] ^= 1;
    reject(&frame)?;
    let mut arbitrary = p.clone();
    arbitrary.proof.openings.constants.fill(E::ZERO);
    arbitrary.proof.openings.plonk_sigmas.fill(E::ZERO);
    for group in arbitrary
        .proof
        .openings
        .quotient_polys
        .chunks_exact_mut(quotient::CHUNKS)
    {
        group[0] += E::ONE;
    }
    verifier.restore_evaluations(&mut arbitrary)?;
    assert_eq!(arbitrary, *p);
    let mut frame = parse()?;
    frame.occupied = 0;
    reject(&frame)?;
    let mut frame = parse()?;
    frame.heads[..HEAD_BYTES].fill(0);
    reject(&frame)?;
    let mut frame = parse()?;
    frame.transcript[..8].fill(255);
    reject(&frame)?;
    let mut frame = parse()?;
    frame.openings.pop();
    reject(&frame)?;
    let mut frame = parse()?;
    frame.openings.extend_from_slice(&[0; 8]);
    reject(&frame)?;
    let mut frame = parse()?;
    frame.openings[..8].fill(255);
    reject(&frame)?;
    let mut frame = parse()?;
    frame.openings[0] ^= 1;
    let forged = norito::encode_canonical(&frame)?;
    assert!(verifier.read(&forged).is_err());
    Ok(forged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_opening_size_counts_unique_positions_and_shared_paths() {
        let mut ids = [0; POSITIONS];
        assert_eq!(initial_bytes(&ids, 83), 83 * 8 + DEPTH * 96);
        ids[6] = 1;
        assert_eq!(initial_bytes(&ids, 83), 2 * 83 * 8 + (DEPTH - 1) * 96);
        ids[6] = (1 << DEPTH) - 1;
        assert_eq!(initial_bytes(&ids, 91), 2 * 91 * 8 + 2 * (DEPTH - 1) * 96);
        ids[1] = ids[6];
        assert_eq!(initial_bytes(&ids, 83), 2 * 83 * 8 + 2 * (DEPTH - 1) * 96);
    }

    #[test]
    fn hints_preserve_order_repetitions_and_exact_padding() -> Result<()> {
        let mut positions = [0; POSITIONS];
        positions[0] = (1 << DEPTH) - 1;
        positions[2] = 1;
        positions[POSITIONS - 1] = positions[0];
        for paired in [false, true] {
            let mut raw = pack_hints(&positions, paired)?;
            assert_eq!(raw.len(), 58);
            assert_eq!(&raw[..6], &[255, 255, 31, 0, 0, 4]);
            assert_eq!(raw[57], if paired { 127 } else { 63 });
            assert_eq!(unpack_hints(&raw)?, (positions, paired));
            raw[57] |= 128;
            assert!(unpack_hints(&raw).is_err());
        }
        assert!(pack_hints(&positions[1..], true).is_err());
        positions[0] += 1;
        assert!(pack_hints(&positions, true).is_err());
        Ok(())
    }

    // Exercise the projection independently of the expensive verifier.
    // Wallet tests recover the exact signed contents of real cyclic proofs.
    #[test]
    fn transfer_projection_restores_exact_inputs_and_rejects_redundant_heads() -> Result<()> {
        let root = Digest {
            elements: [F::ONE; 4],
        };
        let tag = Digest {
            elements: [F::NEG_ONE; 4],
        };
        let head = |i| Digest {
            elements: [F::from_canonical_usize(i + 1); 4],
        };
        let signature = [0x5a; crate::approvals::SIZE];
        let payment = Transfer::Payment {
            root,
            sender: 0,
            tag,
        };
        let fixture = |occupied: u32, tag: Digest, code: u8| {
            let mut transcript = vec![42; 128];
            transcript.extend_from_slice(&digest_bytes(root));
            transcript.push(code);
            transcript.extend_from_slice(&digest_bytes(tag));
            CompactProofV1 {
                version: 1,
                transcript,
                occupied,
                heads: (0..COUNT)
                    .filter(|&i| occupied & (1 << i) != 0)
                    .flat_map(|i| digest_bytes(head(i)))
                    .collect(),
                openings: vec![7; 256],
            }
        };
        // Recipient at slot 3, sequence 2. The debit supplied either
        // one or both previous heads. The quote always supplied the second.
        // Slot 1 also grew independently of the payment.
        for known in [1, 3] {
            let occupied = 0x107 | (known << 24);
            let full = fixture(occupied, tag, (2 << 3) | SEND as u8);
            let signed = norito::encode_canonical(&full)?;
            let frame = payment.pack(&signed, &signature)?;
            let (restored, sent, sig) = payment.unpack(&frame, signed.len())?;
            assert_eq!(restored, signed);
            assert_eq!(sig, signature);
            assert_eq!(sent, Statement::parse(&full.statement()?)?);
            assert!(payment.unpack(&frame, signed.len() - 1).is_err());
            let credit = Transfer::Credit {
                sent: &sent,
                recipient: 3,
                opening: head(25),
            };
            let mut full = fixture(
                0x0700_0307,
                credit_tag(&sent),
                (3 << 6) | (2 << 3) | RECEIVE as u8,
            );
            let signed = norito::encode_canonical(&full)?;
            let frame = credit.pack(&signed, &signature)?;
            let (restored, received, sig) = credit.unpack(&frame, signed.len())?;
            assert_eq!(restored, signed);
            assert_eq!(sig, signature);
            assert_eq!(received, Statement::parse(&full.statement()?)?);
            assert!(payment.unpack(&frame, signed.len()).is_err());
            let fields = wire::TransferFrameV1::unpack(Domain::Credit, &frame, signed.len())?;
            assert_eq!(
                fields.heads,
                [digest_bytes(head(9)), digest_bytes(head(26))].concat()
            );
            let bad = |occupied: u32, heads: &[u8]| -> Result<()> {
                let mut altered: wire::TransferFrameV1 = norito::decode_canonical(&frame)?;
                altered.occupied = occupied;
                altered.heads = heads.to_vec();
                let extra = norito::encode_canonical(&altered)?;
                assert!(credit.unpack(&extra, signed.len() + 1024).is_err());
                Ok(())
            };
            bad(fields.occupied, &full.heads)?;
            bad(fields.occupied, &fields.heads[..32])?;
            bad(fields.occupied, &fields.heads[1..])?;
            bad(fields.occupied, &[0; 64])?;
            bad(full.occupied & !4, &fields.heads)?;
            bad(full.occupied | (1 << 14), &fields.heads)?;
            full.heads[0] ^= 1;
            assert!(
                credit
                    .pack(&norito::encode_canonical(&full)?, &signature)
                    .is_err()
            );
            let mismatched = Transfer::Credit {
                sent: &sent,
                recipient: 3,
                opening: head(24),
            };
            assert!(mismatched.pack(&signed, &signature).is_err());
            let mut occupied_current = sent;
            occupied_current.history[26] = head(26);
            assert!(
                Transfer::Credit {
                    sent: &occupied_current,
                    recipient: 3,
                    opening: head(25)
                }
                .pack(&signed, &signature)
                .is_err()
            );
        }
        for mask in [0, 1, 5, 255] {
            assert!(payment.projection(mask).is_err());
        }
        assert!(
            Transfer::Payment {
                root,
                sender: 4,
                tag
            }
            .projection(3)
            .is_err()
        );
        Ok(())
    }

    #[test]
    fn statement_round_trips_every_slot_and_event_boundary() -> Result<()> {
        for slot in 0..WALLETS {
            for seq in 0..EVENTS {
                // Include every event and exercise the high bit of the
                // history mask. Bootstrap has no predecessor, even on a
                // slot with a neighboring nonempty row.
                let op = match seq {
                    0 => BOOT,
                    1 => LOAD,
                    2 => SEND,
                    7 => REDEEM,
                    _ => RECEIVE,
                };
                let n = slot * EVENTS + seq + 1;
                let mut history = [Digest::ZERO; COUNT];
                for (i, h) in history.iter_mut().take(n).enumerate() {
                    h.elements[0] = F::from_canonical_usize(i + 1);
                }
                let tag = Digest {
                    elements: [F::NEG_ONE; 4],
                };
                let prev = if seq == 0 {
                    Digest::ZERO
                } else {
                    history[n - 2]
                };
                let mut inputs = vec![F::ONE; 4];
                inputs.extend([
                    F::from_canonical_usize(slot),
                    F::from_canonical_usize(seq),
                    F::from_canonical_u32(op),
                ]);
                for h in [history[n - 1], tag, event_digest(prev, op, tag)]
                    .into_iter()
                    .chain(history)
                {
                    inputs.extend(h.elements);
                }
                let wire = CompactProofV1::project(vec![9], &inputs, Vec::new())?;
                assert_eq!(wire.transcript.len(), 1 + STATEMENT_BYTES);
                assert_eq!(
                    wire.transcript[1 + HEAD_BYTES],
                    ((n - 1) * 8 + op as usize) as u8
                );
                assert_eq!(wire.heads.len(), n * HEAD_BYTES);
                assert_eq!(wire.statement()?, inputs);
            }
        }
        Ok(())
    }

    #[test]
    fn rejects_mismatched_head_event_and_noncanonical_statement_fields() -> Result<()> {
        let mut wire = CompactProofV1 {
            version: 1,
            transcript: vec![0; STATEMENT_BYTES],
            occupied: 7,
            heads: vec![1; 3 * HEAD_BYTES],
            openings: Vec::new(),
        };
        let code = 2 << 3 | SEND as u8;
        wire.transcript[HEAD_BYTES] = code;
        let inputs = wire.statement()?;
        let project = |words: &[F]| CompactProofV1::project(Vec::new(), words, Vec::new());
        project(&inputs)?;
        assert!(project(&inputs[1..]).is_err());
        for (i, delta) in [(4, 4), (5, 8), (6, 8), (7, 1), (15, 1), (19 + 4, 1)] {
            let mut wrong = inputs.clone();
            wrong[i] += F::from_canonical_u32(delta);
            assert!(project(&wrong).is_err());
        }
        for bad in [0, 8 | SEND as u8, 16 | LOAD as u8, 16 | 7] {
            wire.transcript[HEAD_BYTES] = bad;
            assert!(wire.statement().is_err());
        }
        wire.transcript[HEAD_BYTES] = code;
        wire.occupied = 5;
        wire.heads.truncate(2 * HEAD_BYTES);
        assert!(wire.statement().is_err());
        wire.occupied = 7;
        assert!(wire.statement().is_err());
        wire.heads.extend_from_slice(&[255; HEAD_BYTES]);
        assert!(wire.statement().is_err());
        wire.heads.fill(1);
        for offset in [0, HEAD_BYTES + 1] {
            wire.transcript[offset..offset + 8].fill(255);
            assert!(wire.statement().is_err());
            wire.transcript[offset..offset + 8].fill(0);
        }
        wire.transcript.pop();
        assert!(wire.statement().is_err());
        Ok(())
    }
}
