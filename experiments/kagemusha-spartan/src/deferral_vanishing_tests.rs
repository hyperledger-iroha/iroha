//! A kind whose term vanishes is not evaluated, and nothing else changes.
//! A five-kind fold whose claims all keep `c2 = 0` (a history without
//! ArchiveSent) gives the same `q` without running ArchiveSent's matrices
//! only while its mask keeps `c2` zero too: an honest mask is random in every
//! coordinate, so the masked curve leaves `c2 = 0` past the four nodes and
//! ArchiveSent is evaluated. An evaluation at a fresh claim's corner runs only
//! that claim's kind. Every result equals a reference that evaluates every
//! kind everywhere.

use super::*;
use crate::fs::SpikeRng;
use ff::Field;
use iroha_pasta::Fp;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Distinct matrix dimensions and challenge degrees, counting each evaluated point.
fn counted_kinds<F: PrimeField>(installed: usize) -> (MatPoly<F>, Vec<Arc<AtomicUsize>>) {
    let calls: Vec<Arc<AtomicUsize>> = (0..installed).map(|_| Arc::default()).collect();
    let kinds = (0..installed)
        .map(|index| {
            let count = calls[index].clone();
            Kind {
                sx: 4 + index % 3,
                sz: 3 + index % 2,
                deg: (usize::from(index != 0), 1),
                eval: Box::new(move |ch: &[F], rx: &[F], ry: &[F]| {
                    count.fetch_add(1, Ordering::Relaxed);
                    let x = rx.iter().copied().product::<F>();
                    let y = ry.iter().copied().product::<F>();
                    let tag = F::from((index + 1) as u64);
                    let challenges = if index == 0 { ch[1] } else { ch[0] * ch[1] };
                    (
                        tag + x + ch[1] * y,
                        tag.double() + x * y + rx[0],
                        tag * tag + tag * challenges * x * y,
                    )
                }),
                eval_many: None,
            }
        })
        .collect();
    (MatPoly::with_min_vec(kinds, 0, 0), calls)
}

fn counts(calls: &[Arc<AtomicUsize>]) -> Vec<usize> {
    calls.iter().map(|c| c.swap(0, Ordering::Relaxed)).collect()
}

/// Every kind's term at `point`, each kind evaluated.
fn reference_eval(poly: &MatPoly<Fp>, point: &[Fp]) -> Fp {
    (0..poly.kinds.len())
        .map(|k| {
            let (ch, rx, ry) = poly.kind_inputs(k, point);
            poly.kind_term(k, point, (poly.kinds[k].eval)(ch, rx, ry))
        })
        .sum()
}

/// `restrict` from every kind evaluated at every point of the masked curve.
fn reference_q(poly: &MatPoly<Fp>, claims: &[Claim<Fp>; 4], mask: &[Fp]) -> Vec<Fp> {
    let values: Vec<Fp> = (0..=poly.degree())
        .map(|t| reference_eval(poly, &masked_curve(claims, mask, Fp::from(t as u64))))
        .collect();
    interpolate(&values)
}

/// An honest mask: every coordinate random, `c2` included.
fn honest_mask(poly: &MatPoly<Fp>, rng: &mut SpikeRng) -> Vec<Fp> {
    (0..poly.n()).map(|_| rng.scalar()).collect()
}

fn fresh(poly: &MatPoly<Fp>, rng: &mut SpikeRng, kind: usize) -> Claim<Fp> {
    let k = &poly.kinds[kind];
    let ch: Vec<Fp> = (0..2).map(|_| rng.scalar()).collect();
    let rx: Vec<Fp> = (0..k.sx).map(|_| rng.scalar()).collect();
    let ry: Vec<Fp> = (0..k.sz).map(|_| rng.scalar()).collect();
    Claim {
        point: poly.fresh_point(kind, rng.scalar(), &ch, &rx, &ry),
        value: Fp::ZERO,
    }
}

/// A folded accumulator: every coordinate random, `c2` zero unless the
/// history it folds had an ArchiveSent.
fn inherited(poly: &MatPoly<Fp>, rng: &mut SpikeRng, archive: bool) -> Claim<Fp> {
    let mut point: Vec<Fp> = (0..poly.n()).map(|_| rng.scalar()).collect();
    if !archive {
        point[poly.c2_at().expect("five kinds")] = Fp::ZERO;
    }
    Claim {
        point,
        value: Fp::ZERO,
    }
}

#[test]
fn a_fold_without_archive_sent_skips_its_matrices_only_under_a_c2_zero_mask() {
    let (poly, calls) = counted_kinds(MAX_KINDS);
    let mut rng = SpikeRng::new(b"vanishing kinds: fold");
    let c2 = poly.c2_at().expect("five kinds");
    for (predecessor, incoming) in [(1, 0), (3, 1), (2, 1), (0, 1)] {
        let claims = [
            inherited(&poly, &mut rng, false),
            fresh(&poly, &mut rng, predecessor),
            inherited(&poly, &mut rng, false),
            fresh(&poly, &mut rng, incoming),
        ];
        // An honest mask moves c2 off zero past the nodes: every kind runs.
        let honest = honest_mask(&poly, &mut rng);
        let q = restrict(&poly, &claims, &honest);
        let evaluated = counts(&calls);
        assert_eq!(q, reference_q(&poly, &claims, &honest), "the same q");
        assert!(
            evaluated.iter().all(|c| *c > 0),
            "every kind under an honest mask: {evaluated:?}"
        );
        assert_eq!(
            restrict_pointwise(&poly, &claims, &honest),
            q,
            "pointwise agrees"
        );
        counts(&calls);
        // A mask whose c2 is zero keeps the whole curve at c2 = 0: the skip
        // still applies, exactly.
        let mut kept = honest_mask(&poly, &mut rng);
        kept[c2] = Fp::ZERO;
        let q = restrict(&poly, &claims, &kept);
        let skipped = counts(&calls);
        assert_eq!(q, reference_q(&poly, &claims, &kept), "the same q");
        assert_eq!(
            skipped[ARCHIVE_SENT_KIND], 0,
            "ArchiveSent's matrices are not run"
        );
        assert!(
            skipped[..ARCHIVE_SENT_KIND].iter().all(|c| *c > 0),
            "the other kinds are: {skipped:?}"
        );
        assert_eq!(
            restrict_pointwise(&poly, &claims, &kept),
            q,
            "pointwise agrees"
        );
        counts(&calls);
    }
}

#[test]
fn a_fold_over_an_archive_sent_history_evaluates_every_kind() {
    let (poly, calls) = counted_kinds(MAX_KINDS);
    let mut rng = SpikeRng::new(b"vanishing kinds: archive history");
    // An accumulator from a history with ArchiveSent in any slot, or a
    // fresh ArchiveSent claim, puts c2 off zero somewhere on the curve.
    for slot in 0..4 {
        let mut claims = [
            inherited(&poly, &mut rng, false),
            fresh(&poly, &mut rng, 1),
            inherited(&poly, &mut rng, false),
            fresh(&poly, &mut rng, 0),
        ];
        claims[slot] = if slot % 2 == 0 {
            inherited(&poly, &mut rng, true)
        } else {
            fresh(&poly, &mut rng, ARCHIVE_SENT_KIND)
        };
        let mask = honest_mask(&poly, &mut rng);
        let q = restrict(&poly, &claims, &mask);
        let evaluated = counts(&calls);
        assert_eq!(q, reference_q(&poly, &claims, &mask), "the same q");
        assert!(
            evaluated.iter().all(|c| *c > 0),
            "every kind: {evaluated:?}"
        );
        counts(&calls);
    }
}

#[test]
fn a_fresh_corner_evaluates_only_its_kind() {
    let (poly, calls) = counted_kinds(MAX_KINDS);
    let mut rng = SpikeRng::new(b"vanishing kinds: corners");
    for kind in 0..MAX_KINDS {
        let claim = fresh(&poly, &mut rng, kind);
        let value = poly.eval(&claim.point);
        let evaluated = counts(&calls);
        assert_eq!(
            value,
            reference_eval(&poly, &claim.point),
            "kind {kind}: the same value"
        );
        let mut expected = vec![0; MAX_KINDS];
        expected[kind] = 1;
        assert_eq!(evaluated, expected, "kind {kind}: only its own matrices");
        counts(&calls);
    }
    // A random point selects every kind, and the batched form agrees.
    let points: Vec<Vec<Fp>> = (0..6)
        .map(|i| inherited(&poly, &mut rng, i % 2 == 0).point)
        .collect();
    let many = poly.eval_many(&points);
    for (point, value) in points.iter().zip(many) {
        assert_eq!(value, reference_eval(&poly, point));
        assert_eq!(value, poly.eval(point));
    }
}

/// The one-proof slot order `[A, B, A, B]`. Under a zero mask the general
/// restriction commits the unmasked cubic through the pair and zeros up to
/// the masked degree; under an honest mask it is `P` along the masked curve,
/// which leaves that cubic. Restriction depends only on the points (the
/// caller bends q later), so the duplicate points may assert different
/// values. Returns the zero-mask and the honestly masked q.
fn check_one_proof_order<F: crate::fs::Scalar>(
    poly: &MatPoly<F>,
    calls: &[Arc<AtomicUsize>],
    rng: &mut SpikeRng,
    first: &[F],
    second: &[F],
) -> (Vec<F>, Vec<F>) {
    let claims = std::array::from_fn(|i| Claim {
        point: if i % 2 == 0 { first } else { second }.to_vec(),
        value: F::from((i + 17) as u64),
    });
    let cubic = 3 * poly.line_degree();
    let unmasked = restrict(poly, &claims, &vec![F::ZERO; poly.n()]);
    assert_eq!(unmasked.len(), poly.degree() + 1);
    assert!(
        unmasked[cubic + 1..].iter().all(|&v| v == F::ZERO),
        "no quartic part without a mask"
    );
    // An independently evaluated off-grid point checks the unmasked cubic.
    let beta = F::from(poly.degree() as u64 + 23);
    assert_eq!(horner(&unmasked, beta), poly.eval(&curve(&claims, beta)));
    // An honest mask is random in every coordinate, so the fold's curve
    // leaves the cubic: q is `P` along the masked curve, every kind sampled
    // within its quartic bound.
    let mask: Vec<F> = (0..poly.n()).map(|_| rng.scalar()).collect();
    let _ = counts(calls);
    let q = restrict(poly, &claims, &mask);
    let masked_samples = counts(calls);
    for (k, &count) in masked_samples.iter().enumerate() {
        let bound = poly.kind_degree(k) + 1;
        assert!(
            (1..=bound).contains(&count),
            "kind {k} under an honest mask: {count} points, bound {bound}"
        );
    }
    assert_eq!(q.len(), poly.degree() + 1);
    assert_eq!(
        q,
        restrict_pointwise(poly, &claims, &mask),
        "the masked coefficients are the pointwise ones"
    );
    assert_eq!(
        horner(&q, beta),
        poly.eval(&masked_curve(&claims, &mask, beta)),
        "off the grid on the masked curve"
    );
    for (t, claim) in claims.iter().enumerate() {
        assert_eq!(
            masked_curve(&claims, &mask, F::from(t as u64)),
            claim.point,
            "the masked curve passes through node {t}"
        );
    }
    assert_ne!(
        q[..=cubic],
        unmasked[..=cubic],
        "the unmasked cubic's coefficients are not a masked fold's"
    );
    let _ = counts(calls);
    (unmasked, q)
}

#[test]
fn a_one_proof_fold_restricts_on_its_masked_curve() {
    fn check_field<F: crate::fs::Scalar>() {
        let mut rng = SpikeRng::new(b"repeated matrix pair");
        for installed in 2..=MAX_KINDS {
            let (poly, calls) = counted_kinds::<F>(installed);
            let mut first: Vec<_> = (0..poly.n()).map(|_| rng.scalar()).collect();
            let mut second: Vec<_> = (0..poly.n()).map(|_| rng.scalar()).collect();
            let (unmasked, q) = check_one_proof_order(&poly, &calls, &mut rng, &first, &second);
            assert_ne!(
                unmasked[3 * poly.line_degree()],
                F::ZERO,
                "the cubic's full degree is attained"
            );
            assert_ne!(
                q[poly.degree()],
                F::ZERO,
                "the masked fold's full degree is attained"
            );

            let (constant, _) = check_one_proof_order(&poly, &calls, &mut rng, &first, &first);
            assert_eq!(constant[0], poly.eval(&first));
            assert!(constant[1..].iter().all(|&v| v == F::ZERO));

            if installed == MAX_KINDS {
                // Receive and Control endpoints, c2 identically zero: an
                // honest mask still samples every kind, ArchiveSent included.
                let c1 = poly.c1_at().unwrap();
                let c2 = poly.c2_at().unwrap();
                first[0] = F::ZERO;
                first[c1] = F::ZERO;
                second[0] = F::ONE;
                second[c1] = F::ONE;
                first[c2] = F::ZERO;
                second[c2] = F::ZERO;
                check_one_proof_order(&poly, &calls, &mut rng, &first, &second);
            }
        }
    }
    check_field::<Fp>();
    check_field::<iroha_pasta::Fq>();
}
