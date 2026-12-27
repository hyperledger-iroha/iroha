//! Bind the private generator fold to exact recursive proof ports.
use super::*;
use crate::{
    generator_claim as gc,
    ipa::{Claim, F, Gens},
    native::engine::VerifiedFoldSources,
};
use iroha_pasta::{Ep, Eq, PastaAffine, PastaCurve};

/// The domain of the primary matrix fold mask's stream.
pub(crate) const PRIMARY_MATRIX_MASK: &[u8] = b"primary matrix fold mask";
/// The domain of the secondary matrix fold mask's stream.
pub(crate) const SECONDARY_MATRIX_MASK: &[u8] = b"secondary matrix fold mask";

/// One uniform scalar per accumulator coordinate from this operation's
/// entropy, on the side's own stream. Each attempt draws fresh entropy, so a
/// mask never serves two fold challenges.
pub(crate) fn matrix_fold_mask<S: Scalar>(
    entropy: &crate::fs::ProofEntropy,
    purpose: &[u8],
    n: usize,
) -> Vec<S> {
    let mut stream = entropy.stream(purpose);
    (0..n).map(|_| stream.scalar()).collect()
}

/// The public mask of a benchmark circuit, which has no operation entropy
/// (like its `binding_mu`). Native operations never use it.
pub(crate) fn benchmark_matrix_fold_mask<S: Scalar>(purpose: &[u8], n: usize) -> Vec<S> {
    let mut rng =
        crate::fs::SpikeRng::new(&[b"kagemusha-spartan/benchmark/".as_slice(), purpose].concat());
    (0..n).map(|_| rng.scalar()).collect()
}

/// One fresh private restructuring witness, shared by both proof halves, with
/// the private masks of both matrix folds.
pub struct GeneratorFolds {
    pub(super) mu: zeroize::Zeroizing<crate::verifier::Fq>,
    pub(super) matrix_mask_p: zeroize::Zeroizing<Vec<Fp>>,
    pub(super) matrix_mask_s: zeroize::Zeroizing<Vec<crate::verifier::Fq>>,
    pub p: gc::Fold<Eq>,
    pub s: gc::Fold<Ep>,
    pub tp: gc::Trace<Eq>,
    pub ts: gc::Trace<Ep>,
}

fn coordinate_limbs<C: PastaCurve>(point: &crate::ipa::Aff<C>) -> [u128; 4] {
    let (x, y) = Option::from(point.coordinates()).unwrap_or((C::Base::ZERO, C::Base::ZERO));
    let x = x.to_repr();
    let y = y.to_repr();
    [
        u128::from_le_bytes(x[..16].try_into().unwrap()),
        u128::from_le_bytes(x[16..].try_into().unwrap()),
        u128::from_le_bytes(y[..16].try_into().unwrap()),
        u128::from_le_bytes(y[16..].try_into().unwrap()),
    ]
}

fn traced_io<C: PastaCurve>(tr: &crate::verifier::Trace<C>) -> Result<&[F<C>], &'static str> {
    tr.circuit
        .as_ref()
        .map(|c| c.io_full.as_slice())
        .ok_or("missing inherited generator claim")
}

fn inherited_words<S>(io: &[S], k: usize) -> Result<&[S], &'static str> {
    io.get(gc::IO_START..gc::IO_START + 4 + k)
        .ok_or("missing inherited generator claim")
}

/// Decode the exact canonical inherited generator claim from authenticated IO.
pub fn inherited_generator_claim<C: PastaCurve>(
    tr: &crate::verifier::Trace<C>,
    gens: &Gens<C>,
) -> Result<Claim<C>, &'static str> {
    inherited_generator_claim_from_io(traced_io(tr)?, gens)
}

/// Decode the generator claim in the complete public inputs of a linked proof.
pub(crate) fn inherited_generator_claim_from_io<C: PastaCurve>(
    io: &[F<C>],
    gens: &Gens<C>,
) -> Result<Claim<C>, &'static str> {
    let words = inherited_words(io, gens.g.len().ilog2() as usize)?;
    let mut enc = [[0u8; 32]; 2];
    for i in 0..4 {
        let b = words[i].to_repr();
        if b[16..].iter().any(|b| *b != 0) {
            return Err("generator coordinate limb exceeds 128 bits");
        }
        enc[i / 2][(i % 2) * 16..(i % 2 + 1) * 16].copy_from_slice(&b[..16]);
    }
    let x =
        Option::<C::Base>::from(C::Base::from_repr(enc[0])).ok_or("noncanonical generator x")?;
    let y =
        Option::<C::Base>::from(C::Base::from_repr(enc[1])).ok_or("noncanonical generator y")?;
    let g = if x == C::Base::ZERO && y == C::Base::ZERO {
        C::identity().to_affine()
    } else {
        Option::from(crate::ipa::Aff::<C>::from_xy(x, y)).ok_or("off-curve inherited generator")?
    };
    Ok(Claim {
        g,
        us: words[4..].to_vec(),
    })
}

fn prove_sources<C: PastaCurve>(
    gens: &Gens<C>,
    relation: [u8; 32],
    proofs: &[(&crate::spartan::Proof<C>, &crate::verifier::Trace<C>)],
    entropy: &crate::fs::ProofEntropy,
    purpose: &[u8],
    checked_head: Option<&[gc::VerifiedBlocks<C>; 2]>,
) -> Result<(gc::Fold<C>, gc::Trace<C>), &'static str>
where
    F<C>: Scalar,
{
    let (proof, tr) = proofs[0];
    let own = Claim {
        g: proof.ipa.g_final,
        us: tr.us.clone(),
    };
    let inherited = inherited_generator_claim(tr, gens)?;
    let incoming = match proofs.get(1) {
        Some((_, trace)) => Some([
            trace.us.as_slice(),
            &inherited_words(traced_io(trace)?, gens.g.len().ilog2() as usize)?[4..],
        ]),
        None => None,
    };
    gc::prove_predecessors(
        gens,
        relation,
        [own, inherited],
        incoming,
        entropy,
        purpose,
        checked_head,
    )
}

/// Decisions from the native verifier. A head-only receipt leaves both
/// incoming points to the general fold's local correction.
enum FoldDecisions<'a> {
    All(&'a VerifiedFoldSources<'a>),
    DerivePeer(Option<&'a VerifiedFoldSources<'a>>),
}

impl GeneratorFolds {
    /// Native callers supply one fresh entropy owner for this retained operation.
    pub fn prepare(
        gens: &PairGens,
        pairs: &[TracedPair],
        entropy: &crate::fs::ProofEntropy,
    ) -> Result<Self, &'static str> {
        Self::prepare_inner(gens, pairs, entropy, FoldDecisions::DerivePeer(None))
    }

    pub(crate) fn prepare_verified(
        receipt: &VerifiedFoldSources<'_>,
        entropy: &crate::fs::ProofEntropy,
    ) -> Result<Self, &'static str> {
        let (gens, pairs) = receipt.sources();
        Self::prepare_inner(gens, pairs, entropy, FoldDecisions::All(receipt))
    }

    /// Use only the checked payer's blocks in the two-proof ArchiveSent fold.
    pub(crate) fn prepare_with_verified_head(
        receipt: &VerifiedFoldSources<'_>,
        pairs: &[TracedPair],
        entropy: &crate::fs::ProofEntropy,
    ) -> Result<Self, &'static str> {
        let (gens, checked) = receipt.sources();
        let [payer, _] = pairs else {
            return Err("ArchiveSent generator fold proof count");
        };
        if !std::ptr::eq(checked, std::slice::from_ref(payer)) {
            return Err("ArchiveSent payer generator source");
        }
        Self::prepare_inner(
            gens,
            pairs,
            entropy,
            FoldDecisions::DerivePeer(Some(receipt)),
        )
    }

    fn prepare_inner(
        gens: &PairGens,
        pairs: &[TracedPair],
        entropy: &crate::fs::ProofEntropy,
        decisions: FoldDecisions<'_>,
    ) -> Result<Self, &'static str> {
        if !(1..=2).contains(&pairs.len()) {
            return Err("generator fold proof count");
        }
        let mut relation = [0; 32];
        for i in 0..2 {
            let r = pairs[0].inst_p.io
                [crate::bootstrap_context::CONTEXT_IO + crate::bootstrap_context::RELATION + i]
                .to_repr();
            if r[16..].iter().any(|b| *b != 0) {
                return Err("relation identifier limb");
            }
            relation[16 * i..16 * (i + 1)].copy_from_slice(&r[..16]);
        }
        let ((p, tp), (s, ts)) = match decisions {
            FoldDecisions::All(receipt) => (
                gc::prove_verified_predecessors(
                    receipt.primary(),
                    relation,
                    entropy,
                    b"primary inherited generator fold",
                )?,
                gc::prove_verified_predecessors(
                    receipt.secondary(),
                    relation,
                    entropy,
                    b"secondary inherited generator fold",
                )?,
            ),
            FoldDecisions::DerivePeer(checked) => {
                let head = checked.map(VerifiedFoldSources::head_blocks);
                let ps = pairs
                    .iter()
                    .map(|p| (&p.proof_p, &p.tr_p))
                    .collect::<Vec<_>>();
                let ss = pairs
                    .iter()
                    .map(|p| (&p.proof_s, &p.tr_s))
                    .collect::<Vec<_>>();
                let (p, tp) = prove_sources(
                    &gens.p,
                    relation,
                    &ps,
                    entropy,
                    b"primary inherited generator fold",
                    head.map(|(primary, _)| primary),
                )?;
                let (s, ts) = prove_sources(
                    &gens.s,
                    relation,
                    &ss,
                    entropy,
                    b"secondary inherited generator fold",
                    head.map(|(_, secondary)| secondary),
                )?;
                ((p, tp), (s, ts))
            }
        };
        let mu = zeroize::Zeroizing::new(entropy.stream(b"pair binding privacy mask").scalar());
        let matrix_mask_p = zeroize::Zeroizing::new(matrix_fold_mask(
            entropy,
            PRIMARY_MATRIX_MASK,
            gens.defer_p.n(),
        ));
        let matrix_mask_s = zeroize::Zeroizing::new(matrix_fold_mask(
            entropy,
            SECONDARY_MATRIX_MASK,
            gens.defer_s.n(),
        ));
        Ok(Self {
            p,
            s,
            tp,
            ts,
            mu,
            matrix_mask_p,
            matrix_mask_s,
        })
    }
    pub(super) fn append_shared(&self, values: &mut Vec<u128>) -> (usize, usize) {
        let p = values.len();
        values.extend_from_slice(&self.tp.shared);
        let s = values.len();
        values.extend_from_slice(&self.ts.shared);
        (p, s)
    }
}

fn equal<S: Scalar>(w: &mut Wiring<S>, family: usize, a: VerifierCell, b: VerifierCell) {
    w.push(Array {
        name: "exact inherited generator source",
        family,
        rho: 0,
        r_count: 1,
        fixed: false,
        lookups: vec![],
        widths: vec![],
        values: vec![],
        rows: vec![[
            plus(&a.linear(), &scaled(&b.linear(), -S::ONE)),
            constant(vec![S::ONE]),
            vec![],
        ]],
    });
}
pub(super) fn require_true<S: Scalar>(
    w: &mut Wiring<S>,
    family: usize,
    port: (usize, usize, usize),
) {
    let (a, c, i) = port;
    w.push(Array {
        name: "hard predecessor generator equality",
        family,
        rho: 0,
        r_count: 1,
        fixed: false,
        lookups: vec![],
        widths: vec![],
        values: vec![],
        rows: vec![[
            plus(&link(a, c, vec![Some(i)], S::ONE), &constant(vec![-S::ONE])),
            constant(vec![S::ONE]),
            vec![],
        ]],
    });
}

fn expose<S: Scalar>(w: &mut Wiring<S>, family: usize, sources: &[VerifierCell]) {
    let n = sources.len().next_power_of_two();
    assert_eq!(gc::IO_START % n, 0);
    let io = w.push(Array {
        name: "inherited generator claim public IO",
        family,
        rho: n.ilog2() as usize,
        r_count: sources.len(),
        fixed: false,
        lookups: vec![],
        widths: vec![255],
        rows: vec![],
        values: vec![vec![S::ZERO; n]],
    });
    w.io_arrays.push((io, gc::IO_START));
    for (i, source) in sources.iter().enumerate() {
        equal(
            w,
            family,
            *source,
            VerifierCell {
                array: io,
                cell: 0,
                instance: i,
            },
        );
        w.late_io
            .push((gc::IO_START + i, source.array, source.cell, source.instance));
    }
}

/// Bootstrap starts with the exact public claim (g[0], all-zero u).
pub(super) fn expose_empty<C: PastaCurve>(w: &mut Wiring<F<C>>, family: usize, gens: &Gens<C>)
where
    F<C>: Scalar,
{
    let mut values = coordinate_limbs::<C>(&gens.g[0])
        .map(F::<C>::from_u128)
        .to_vec();
    values.resize(4 + gens.g.len().ilog2() as usize, F::<C>::ZERO);
    expose_constant_words(w, family, &values, "Bootstrap exact empty generator claim");
}

/// A transfer component used by the offline compiler binds the actual public
/// opening of its authenticated retained proof. Its challenges are the exact
/// transcript values that a monetary Send transports.
#[cfg(test)]
pub(super) fn expose_compiler_claim<C: PastaCurve>(
    w: &mut Wiring<F<C>>,
    family: usize,
    gens: &Gens<C>,
    claim: &Claim<C>,
) where
    F<C>: Scalar,
{
    assert_eq!(claim.us.len(), gens.g.len().ilog2() as usize);
    assert!(
        gc::decide(gens, claim),
        "retained IPA opening on the compiler generator basis"
    );
    let mut words = coordinate_limbs::<C>(&claim.g)
        .map(F::<C>::from_u128)
        .to_vec();
    words.extend_from_slice(&claim.us);
    expose_constant_words(w, family, &words, "retained compiler generator claim");
}

fn expose_constant_words<S: Scalar>(
    w: &mut Wiring<S>,
    family: usize,
    values: &[S],
    name: &'static str,
) {
    let a = w.push(Array {
        name,
        family,
        rho: 0,
        r_count: 1,
        fixed: false,
        lookups: vec![],
        widths: vec![255; values.len()],
        rows: values
            .iter()
            .enumerate()
            .map(|(i, v)| {
                [
                    plus(&own(i, 1), &constant(vec![-*v])),
                    constant(vec![S::ONE]),
                    vec![],
                ]
            })
            .collect(),
        values: values.iter().map(|v| vec![*v]).collect(),
    });
    expose(
        w,
        family,
        &(0..values.len())
            .map(|cell| VerifierCell {
                array: a,
                cell,
                instance: 0,
            })
            .collect::<Vec<_>>(),
    );
}

/// Bind own IPA challenges and inherited IO; soft equality compares the exact
/// original coordinate limbs against the corrected, natively decided source.
pub(super) fn scalar_bind<C: PastaCurve>(
    w: &mut Wiring<F<C>>,
    family: usize,
    shared: usize,
    base: usize,
    fold: &gc::Fold<C>,
    tr: &gc::Trace<C>,
    scalars: &[ScalarIdx<F<C>>],
    soft: bool,
) -> Option<VerifierCell>
where
    F<C>: Scalar,
{
    let ports = gc::append_scalar(w, family, shared, base, fold, tr);
    let mut validity = None;
    for slot in 0..2 {
        let i = slot % scalars.len();
        let sc = &scalars[i];
        let leaves = (1usize << w.arrays[sc.io].rho) / 2;
        for j in 0..tr.layout.k {
            for (source, target) in [
                (
                    ports.sources[2 * slot][j],
                    VerifierCell {
                        array: sc.side + crate::scalar::S_BITS,
                        cell: crate::scalar::U,
                        instance: j * sc.q_pad,
                    },
                ),
                (
                    ports.sources[2 * slot + 1][j],
                    VerifierCell {
                        array: sc.io,
                        cell: 0,
                        instance: leaves + gc::IO_START + 4 + j,
                    },
                ),
            ] {
                equal(
                    w,
                    family,
                    VerifierCell {
                        array: source.0,
                        cell: source.1,
                        instance: source.2,
                    },
                    target,
                );
            }
        }
        let source = base + tr.layout.source(2 * slot + 1);
        let mut conjunction = None;
        for limb in 0..4 {
            let original = VerifierCell {
                array: sc.io,
                cell: 0,
                instance: leaves + gc::IO_START + limb,
            };
            let corrected = VerifierCell {
                array: shared,
                cell: 0,
                instance: source + limb,
            };
            if soft && i == 1 {
                let bit = corrected_claim_validity(w, family, original, corrected);
                conjunction = Some(match conjunction {
                    None => bit,
                    Some(prev) => and(w, family, prev, bit),
                });
            } else {
                equal(w, family, original, corrected)
            }
        }
        if conjunction.is_some() {
            validity = conjunction;
        }
    }
    let mut out = (0..4)
        .map(|i| VerifierCell {
            array: shared,
            cell: 0,
            instance: base + tr.layout.output + i,
        })
        .collect::<Vec<_>>();
    out.extend(
        ports
            .output
            .into_iter()
            .map(|(array, cell, instance)| VerifierCell {
                array,
                cell,
                instance,
            }),
    );
    expose(w, family, &out);
    validity
}

fn and<S: Scalar>(
    w: &mut Wiring<S>,
    family: usize,
    a: VerifierCell,
    b: VerifierCell,
) -> VerifierCell {
    let value =
        w.arrays[a.array].values[a.cell][a.instance] * w.arrays[b.array].values[b.cell][b.instance];
    let array = w.push(Array {
        name: "generator equality conjunction",
        family,
        rho: 0,
        r_count: 1,
        fixed: false,
        lookups: vec![],
        widths: vec![1],
        values: vec![vec![value]],
        rows: vec![[a.linear(), b.linear(), own(0, 1)]],
    });
    VerifierCell {
        array,
        cell: 0,
        instance: 0,
    }
}

pub(super) fn bind_relation(
    w: &mut Wiring<Fp>,
    family: usize,
    shared: usize,
    starts: (usize, usize),
    sc: &ScalarIdx<Fp>,
) {
    let leaves = (1usize << w.arrays[sc.io].rho) / 2;
    for start in [starts.0, starts.1] {
        for j in 0..2 {
            equal(
                w,
                family,
                VerifierCell {
                    array: shared,
                    cell: 0,
                    instance: start + j,
                },
                VerifierCell {
                    array: sc.io,
                    cell: 0,
                    instance: leaves
                        + crate::bootstrap_context::CONTEXT_IO
                        + crate::bootstrap_context::RELATION
                        + j,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inherited_claim_uses_the_canonical_words_of_verified_io() {
        fn check<C: PastaCurve>() {
            let gens = Gens::<C>::new(8);
            let start = gc::IO_START;
            let end = start + 4 + 3;
            let mut io = vec![F::<C>::from(11); end + 1];
            let point = gens.g[1];
            io[start..start + 4]
                .copy_from_slice(&coordinate_limbs::<C>(&point).map(F::<C>::from_u128));
            let claim = inherited_generator_claim_from_io(&io, &gens).unwrap();
            assert_eq!(claim.g, point);
            assert_eq!(claim.us, io[start + 4..end]);
            assert!(matches!(
                inherited_generator_claim_from_io(&io[..end - 1], &gens),
                Err("missing inherited generator claim")
            ));
            io[start] = F::<C>::from_u128(u128::MAX) + F::<C>::ONE;
            assert!(matches!(
                inherited_generator_claim_from_io(&io, &gens),
                Err("generator coordinate limb exceeds 128 bits")
            ));
        }
        check::<Ep>();
        check::<Eq>();
    }
}

#[cfg(test)]
mod matrix_mask_tests {
    use super::*;
    use crate::{fs::ProofEntropy, verifier::Fq};
    use ff::Field;
    use iroha_pasta::Fp;

    fn disjoint<S: PartialEq>(a: &[S], b: &[S]) -> bool {
        a.iter().zip(b).all(|(x, y)| x != y)
    }

    #[test]
    fn matrix_fold_masks_are_fresh_per_attempt_and_separate_per_side() {
        // The installed five-family dimensions.
        let (n_p, n_s) = (55, 54);
        let entropy = ProofEntropy::fresh().unwrap();
        let p: Vec<Fp> = matrix_fold_mask(&entropy, PRIMARY_MATRIX_MASK, n_p);
        let s: Vec<Fq> = matrix_fold_mask(&entropy, SECONDARY_MATRIX_MASK, n_s);
        assert_eq!((p.len(), s.len()), (n_p, n_s));
        assert!(p.iter().all(|v| *v != Fp::ZERO) && s.iter().all(|v| *v != Fq::ZERO));
        // One attempt replays its own masks exactly (its first-phase replay).
        assert_eq!(
            p,
            matrix_fold_mask::<Fp>(&entropy, PRIMARY_MATRIX_MASK, n_p)
        );
        assert_eq!(
            s,
            matrix_fold_mask::<Fq>(&entropy, SECONDARY_MATRIX_MASK, n_s)
        );
        // The two sides read separate streams of the same entropy.
        let s_as_p: Vec<Fp> = matrix_fold_mask(&entropy, SECONDARY_MATRIX_MASK, n_p);
        assert!(
            disjoint(&p, &s_as_p),
            "the primary and secondary masks are separate"
        );
        // Every other stream of the operation is separate from both masks.
        for other in [
            b"primary".as_slice(),
            b"secondary",
            b"primary witness",
            b"secondary witness",
            b"pair binding privacy mask",
            b"primary inherited generator fold",
            b"secondary inherited generator fold",
            b"preparation witness",
            b"preparation relation check",
            b"monetary state nonce",
        ] {
            let o: Vec<Fp> = matrix_fold_mask(&entropy, other, n_p);
            assert!(disjoint(&p, &o), "{}", String::from_utf8_lossy(other));
            assert!(disjoint(&s_as_p, &o), "{}", String::from_utf8_lossy(other));
        }
        // A new attempt draws new entropy, so neither side's mask repeats.
        let next = ProofEntropy::fresh().unwrap();
        assert!(disjoint(
            &p,
            &matrix_fold_mask::<Fp>(&next, PRIMARY_MATRIX_MASK, n_p)
        ));
        assert!(disjoint(
            &s,
            &matrix_fold_mask::<Fq>(&next, SECONDARY_MATRIX_MASK, n_s)
        ));
        // The benchmark mask is a public constant, never an operation's.
        let bench: Vec<Fp> = benchmark_matrix_fold_mask(PRIMARY_MATRIX_MASK, n_p);
        assert_eq!(
            bench,
            benchmark_matrix_fold_mask::<Fp>(PRIMARY_MATRIX_MASK, n_p)
        );
        assert!(disjoint(&bench, &p));
    }
}
