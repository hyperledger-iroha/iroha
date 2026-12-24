//! The public opening only. The enclosing statement supplies the root and ordered claims.
use super::*;
use norito::{
    DecodeLimits, NoritoDeserialize, NoritoSchema, NoritoSerialize,
    core::{WireLayout, WireLayoutGuard, to_bytes_bounded},
};
use p3_field::BasedVectorSpace;
use p3_merkle_tree::PrunedMerklePaths;
use p3_sumcheck::zk::ZkSumcheckData;
use p3_whir::{
    QueryOpenings, SharedProofOpening,
    pcs::zk::{BaseCaseZkProof, BlindedMask, MaskOpeningPair, ZkRoundProof},
};

/// Maximum length of one complete Norito opening, including its header.
pub const MAX_RECORD_BYTES: usize = 4 << 20;
type Frontier = PrunedMerklePaths<F, 8>;
type Rows<T> = SharedProofOpening<T, Frontier>;
type Queries = QueryOpenings<F, E, Frontier>;

#[derive(NoritoSchema, NoritoSerialize, NoritoDeserialize)]
#[norito_schema(name = "iroha::kagemusha_pq::HidingWhirOpeningV1")]
struct Record {
    version: u8,
    arity: u8,
    claims: u8,
    body: Vec<u8>,
}

impl Record {
    fn bytes(&self) -> Result<Vec<u8>> {
        let _layout = WireLayoutGuard::enter(WireLayout::Compact);
        Ok(to_bytes_bounded(self, MAX_RECORD_BYTES)?)
    }
    fn parse(bytes: &[u8], n: usize, count: usize) -> Result<Self> {
        let len = bytes.len();
        ensure!((1..=MAX_RECORD_BYTES).contains(&len), "opening length");
        let budget = DecodeLimits::new(len, len, len, 3 * len + 4096, 8);
        let frame: Self = norito::decode_canonical_with_limits(bytes, budget)?;
        ensure!(
            frame.version == 1 && frame.arity as usize == n && frame.claims as usize == count,
            "opening profile"
        );
        ensure!(frame.bytes()? == bytes, "noncanonical opening frame");
        Ok(frame)
    }
}

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn word(&mut self, x: F) {
        self.0
            .extend_from_slice(&x.as_canonical_u64().to_le_bytes());
    }
    fn ext(&mut self, x: E) {
        let words: &[F] = x.as_basis_coefficients_slice();
        for &word in words {
            self.word(word);
        }
    }
    fn exts(&mut self, x: &[E]) {
        for &value in x {
            self.ext(value);
        }
    }
    fn digest(&mut self, d: &[F; 8]) {
        for &word in d {
            self.word(word);
        }
    }
    fn cap(&mut self, c: &Cap) -> Result<()> {
        ensure!(c.num_roots() == 1, "unexpected commitment cap");
        self.digest(&c.roots()[0]);
        Ok(())
    }
    fn rows<T: Copy>(&mut self, batch: &Rows<T>, put: fn(&mut Self, T)) -> Result<()> {
        for row in &batch.rows {
            for &x in row {
                put(self, x);
            }
        }
        let siblings = &batch.proof.sibling_hashes;
        self.0
            .extend_from_slice(&u16::try_from(siblings.len())?.to_le_bytes());
        for digest in siblings {
            self.digest(digest);
        }
        Ok(())
    }
    fn queries(&mut self, q: &Queries) -> Result<()> {
        match q {
            Queries::Base(rows) => self.rows(rows, Self::word),
            Queries::Extension(rows) => self.rows(rows, Self::ext),
        }
    }
}

pub(super) fn encode(n: usize, p: &Proof) -> Result<Vec<u8>> {
    let mut w = Writer::default();
    w.exts(&p.evals);
    for s in &p.sumchecks {
        ensure!(s.pow_witnesses.is_empty(), "unexpected sumcheck PoW");
        w.ext(s.mu_tilde);
        for coeffs in &s.round_coefficients {
            w.exts(coeffs);
        }
    }
    for cap in &p.sumcheck_mask_commitments {
        w.cap(cap)?;
    }
    for r in &p.rounds {
        w.cap(&r.commitment)?;
        w.cap(&r.mask_commitment)?;
        w.exts(&r.ood_answers);
        w.word(r.pow_witness);
        w.queries(&r.openings)?;
    }
    let b = &p.base_case;
    w.cap(&b.fresh_main_commitment)?;
    for cap in &b.fresh_mask_commitments {
        w.cap(cap)?;
    }
    w.ext(b.masked_claim);
    w.exts(&b.blinded_message);
    w.exts(&b.blinded_randomness);
    for mask in &b.blinded_masks {
        w.exts(&mask.message);
        w.exts(&mask.randomness);
    }
    w.word(b.pow_witness);
    w.queries(&b.source_openings)?;
    w.rows(&b.fresh_main_openings, Writer::ext)?;
    for pair in &b.mask_openings {
        w.rows(&pair.carried, Writer::ext)?;
        w.rows(&pair.fresh, Writer::ext)?;
    }
    Record {
        version: 1,
        arity: n.try_into()?,
        claims: p.evals.len().try_into()?,
        body: w.0,
    }
    .bytes()
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> Result<[u8; N]> {
        let (head, rest) = self.0.split_at_checked(N).context("truncated opening")?;
        self.0 = rest;
        Ok(head.try_into()?)
    }
    fn many<T>(
        &mut self,
        count: usize,
        mut read: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<Vec<T>> {
        (0..count).map(|_| read(self)).collect()
    }
    fn word(&mut self) -> Result<F> {
        base(u64::from_le_bytes(self.take()?))
    }
    fn ext(&mut self) -> Result<E> {
        Ok(E::new([
            self.word()?,
            self.word()?,
            self.word()?,
            self.word()?,
        ]))
    }
    fn digest(&mut self) -> Result<[F; 8]> {
        let mut digest = [F::ZERO; 8];
        for x in &mut digest {
            *x = self.word()?;
        }
        Ok(digest)
    }
    fn cap(&mut self) -> Result<Cap> {
        Ok(Cap::new(vec![self.digest()?]))
    }
    fn no_pow(&mut self) -> Result<F> {
        let word = self.word()?;
        ensure!(word == F::ZERO, "unexpected PoW");
        Ok(word)
    }
    fn rows<T>(
        &mut self,
        queries: usize,
        width: usize,
        height: usize,
        read: fn(&mut Self) -> Result<T>,
    ) -> Result<Rows<T>> {
        // WHIR keeps repeated draws in transcript order. A saturated domain
        // opens every row once. Only the pruned frontier varies in length.
        let count = queries.min(height);
        let rows = self.many(count, |r| r.many(width, read))?;
        let len = usize::from(u16::from_le_bytes(self.take()?));
        ensure!(
            len <= count * height.ilog2() as usize && len <= self.0.len() / 64,
            "invalid frontier length"
        );
        let sibling_hashes = self.many(len, Self::digest)?;
        Ok(Rows {
            rows,
            proof: Frontier { sibling_hashes },
        })
    }

    fn proof(mut self, cfg: &Config, count: usize) -> Result<Proof> {
        let evals = self.many(count, Self::ext)?;
        let mut sumchecks = Vec::new();
        for &k in cfg.folding_schedule() {
            sumchecks.push(ZkSumcheckData {
                mu_tilde: self.ext()?,
                round_coefficients: self.many(k, |r| r.many(masks().ell_zk - 1, Self::ext))?,
                pow_witnesses: Vec::new(),
            });
        }
        let sumcheck_mask_commitments = self.many(cfg.n_rounds() + 1, Self::cap)?;
        let mut rounds = Vec::new();
        for (i, round) in cfg.round_parameters().iter().enumerate() {
            let width = 1 << cfg.round_folding_factor(i);
            let height = round.domain_size / width;
            rounds.push(ZkRoundProof {
                commitment: self.cap()?,
                mask_commitment: self.cap()?,
                ood_answers: self.many(round.ood_samples, Self::ext)?,
                pow_witness: self.no_pow()?,
                openings: if i == 0 {
                    Queries::Base(self.rows(round.num_queries, width, height, Self::word)?)
                } else {
                    Queries::Extension(self.rows(round.num_queries, width, height, Self::ext)?)
                },
            });
        }
        let bc = cfg.base_case_config();
        let fresh_main_commitment = self.cap()?;
        let fresh_mask_commitments = self.many(bc.mask_groups.len(), Self::cap)?;
        let masked_claim = self.ext()?;
        let blinded_message = self.many(bc.code.message_len, Self::ext)?;
        let blinded_randomness = self.many(bc.code.randomness_len, Self::ext)?;
        let mut blinded_masks = Vec::new();
        for g in &bc.mask_groups {
            for _ in 0..g.width {
                blinded_masks.push(BlindedMask {
                    message: self.many(g.shape.message_len, Self::ext)?,
                    randomness: self.many(g.shape.randomness_len, Self::ext)?,
                });
            }
        }
        let pow_witness = self.no_pow()?;
        let width = 1 << cfg.final_round_config().folding_factor;
        let source_openings =
            Queries::Extension(self.rows(bc.num_queries, width, bc.code.domain_size, Self::ext)?);
        let fresh_main_openings = self.rows(bc.num_queries, 1, bc.code.domain_size, Self::ext)?;
        let mut mask_openings = Vec::new();
        for g in &bc.mask_groups {
            mask_openings.push(MaskOpeningPair {
                carried: self.rows(bc.mask_queries, g.width, g.shape.domain_size, Self::ext)?,
                fresh: self.rows(bc.mask_queries, g.width, g.shape.domain_size, Self::ext)?,
            });
        }
        ensure!(self.0.is_empty(), "unused opening bytes");
        let base_case = BaseCaseZkProof {
            fresh_main_commitment,
            fresh_mask_commitments,
            masked_claim,
            blinded_message,
            blinded_randomness,
            blinded_masks,
            pow_witness,
            source_openings,
            fresh_main_openings,
            mask_openings,
        };
        Ok(Proof {
            evals,
            sumchecks,
            sumcheck_mask_commitments,
            rounds,
            base_case,
        })
    }
}

/// Verify the canonical public record against an independently supplied
/// commitment and the ordered low-index-first quadratic evaluation statement.
pub fn verify_record(
    bytes: &[u8],
    expected_root: [u64; 8],
    points: &[Vec<[u64; 2]>],
    expected: &[[u64; 2]],
) -> Result<()> {
    let count = points.len();
    ensure!(
        matches!(count, 2 | 4) && count == expected.len(),
        "invalid batch"
    );
    let n = points[0].len();
    ensure!((19..=21).contains(&n), "unsupported arity");
    let mut digest = [F::ZERO; 8];
    for (x, word) in digest.iter_mut().zip(expected_root) {
        *x = base(word)?;
    }
    let root = Cap::new(vec![digest]);
    let points = points
        .iter()
        .map(|p| point(p, n))
        .collect::<Result<Vec<_>>>()?;
    let expected = expected
        .iter()
        .copied()
        .map(embed)
        .collect::<Result<Vec<_>>>()?;
    let frame = Record::parse(bytes, n, count)?;
    let (config, tree) = parameters(n)?;
    config.validate_initial_claims(count)?;
    let proof = Reader(&frame.body).proof(&config, count)?;
    ensure!(proof.evals == expected, "caller projection mismatch");
    public_check(config, tree, &root, points, &proof)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_field_and_digest_roundtrip() -> Result<()> {
        let words = [0, 1, 2, 3, 4, 5, 6, F::ORDER_U64 - 1].map(F::new);
        let value = E::new([words[7], words[2], words[4], words[3]]);
        let mut writer = Writer::default();
        writer.ext(value);
        writer.cap(&Cap::new(vec![words]))?;
        writer.word(F::ZERO);
        assert_eq!(writer.0.len(), 32 + 64 + 8);
        let mut reader = Reader(&writer.0);
        assert_eq!(reader.ext()?, value);
        assert_eq!(reader.cap()?.roots(), &[words]);
        assert_eq!(reader.no_pow()?, F::ZERO);
        assert!(reader.word().is_err());
        for i in 0..4 {
            let mut invalid = writer.0.clone();
            invalid[8 * i..8 * (i + 1)].copy_from_slice(&F::ORDER_U64.to_le_bytes());
            assert!(Reader(&invalid).ext().is_err());
        }
        assert!(Reader(&1u64.to_le_bytes()).no_pow().is_err());
        Ok(())
    }

    #[test]
    fn frontier_bounds_before_allocation() {
        let mut bytes = vec![0; 8];
        bytes.extend_from_slice(&u16::MAX.to_le_bytes());
        assert!(Reader(&bytes).rows(1, 1, 2, Reader::word).is_err());
        bytes[8..].copy_from_slice(&2u16.to_le_bytes());
        bytes.resize(10 + 2 * 64, 0);
        assert!(Reader(&bytes).rows(1, 1, 2, Reader::word).is_err());
        assert!(Reader(&bytes[..11]).rows(1, 1, 4, Reader::word).is_err());
    }

    #[test]
    fn bounded_norito_container() -> Result<()> {
        let frame = Record {
            version: 1,
            arity: 19,
            claims: 2,
            body: vec![0xA7; 900_000],
        };
        let bytes = frame.bytes()?;
        assert_eq!(Record::parse(&bytes, 19, 2)?.body, frame.body);
        assert!(Record::parse(&bytes, 21, 2).is_err());
        assert!(Record::parse(&bytes, 19, 4).is_err());
        assert!(Record::parse(&bytes[..bytes.len() - 1], 19, 2).is_err());
        let mut trailing = bytes;
        trailing.push(0);
        assert!(Record::parse(&trailing, 19, 2).is_err());
        assert!(Record::parse(&vec![0; MAX_RECORD_BYTES + 1], 19, 2).is_err());
        let alternate = Record {
            version: 2,
            ..frame
        }
        .bytes()?;
        assert!(Record::parse(&alternate, 19, 2).is_err());
        Ok(())
    }

    #[test]
    fn masked_reveals_alone_exceed_budget_for_every_fold_total() -> Result<()> {
        // Relax to every possible number of eliminated coordinates, including
        // schedules the library cannot realize. Charge only the blinded main
        // message and one blinded sumcheck mask per eliminated coordinate.
        for (n, minimum, best_k) in [(19, 12_224, 14), (21, 13_824, 16)] {
            let cfg = parameters(n)?.0;
            let bc = cfg.base_case_config();
            let k: usize = cfg.folding_schedule().iter().sum();
            assert_eq!(bc.code.message_len, 1 << (n - k));
            let mut width = 0;
            for (i, &fold) in cfg.folding_schedule().iter().enumerate() {
                // Odd slots are switch masks, deliberately uncharged here.
                let group = &bc.mask_groups[2 * i];
                assert_eq!(group.width, fold);
                assert!(group.shape.message_len >= 3);
                assert!(group.shape.randomness_len >= 22);
                width += group.width;
            }
            assert_eq!(width, k);
            let best = (0..=n)
                .map(|folded| (32 * ((1usize << (n - folded)) + 25 * folded), folded))
                .min();
            assert_eq!(best, Some((minimum, best_k)));
            assert!(minimum > 5_120);
        }
        Ok(())
    }

    #[test]
    fn configured_rows_match_observed_send_counts() -> Result<()> {
        for (n, quartic, reveals) in [(19, 7619, 74464), (21, 6922, 74688)] {
            let cfg = Config::new(n, params(), masks())?;
            let bc = cfg.base_case_config();
            let groups = &bc.mask_groups;
            assert_eq!(cfg.folding_schedule(), &[6, 5, 4]);
            assert_eq!(cfg.round_parameters()[0].num_queries * 64, 21504);
            let rows = cfg.round_parameters()[1].num_queries * 32
                + bc.num_queries * (16 + 1)
                + 2 * bc.mask_queries * groups.iter().map(|g| g.width).sum::<usize>();
            assert_eq!(rows, quartic);
            let fields = 1
                + bc.code.message_len
                + bc.code.randomness_len
                + groups
                    .iter()
                    .map(|g| g.width * (g.shape.message_len + g.shape.randomness_len))
                    .sum::<usize>();
            assert_eq!(32 * fields, reveals);
        }
        Ok(())
    }
}
