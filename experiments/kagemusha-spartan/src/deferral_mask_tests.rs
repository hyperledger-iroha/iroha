//! The private quartic mask on the deferred matrix claim. These component
//! programs isolate the fold's mask cell, its challenge rows and its published
//! claim on both curves. They are not monetary parameter manifests; native
//! operations draw their masks from `ProofEntropy` (`GeneratorFolds`, one stream per side).

use super::*;
use crate::{
    fs::SpikeRng,
    ipa::{F, Gens},
    native::engine::matrix_accumulator,
    r1cs::{Circuit, Instance, Witness},
    spartan::Link,
    uniform::UniformCircuit,
};
use ff::Field;
use iroha_pasta::PastaCurve;

/// Four kinds of different dimensions whose matrices depend on both LogUp
/// challenges (degrees one and two), with two global padding coordinates on
/// each axis.
fn poly<S: Scalar>() -> MatPoly<S> {
    let kind = |index: usize| {
        let (sx, sz) = (5 + index, 4 + index % 2);
        Kind {
            sx,
            sz,
            deg: (1, 2),
            eval: Box::new(move |ch: &[S], rx: &[S], ry: &[S]| {
                let x: S = rx.iter().copied().sum();
                let y: S = ry.iter().copied().sum();
                let tag = S::from((index + 1) as u64);
                (
                    tag + x + ch[0] * y,
                    tag.double() + x * y * ch[1],
                    tag * tag + ch[1].square() * x + y,
                )
            }),
            eval_many: None,
        }
    };
    MatPoly::with_min([kind(0), kind(1), kind(2), kind(3)], 10, 7)
}

fn fresh<S: Scalar>(poly: &MatPoly<S>, k: usize, rng: &mut SpikeRng) -> Claim<S> {
    let kind = &poly.kinds[k];
    let rx: Vec<S> = (0..kind.sx).map(|_| rng.scalar()).collect();
    let ry: Vec<S> = (0..kind.sz).map(|_| rng.scalar()).collect();
    let ch = [rng.scalar(), rng.scalar()];
    let r: S = rng.scalar();
    let (a, b, c) = (kind.eval)(&ch, &rx, &ry);
    Claim {
        point: poly.fresh_point(k, r, &ch, &rx, &ry),
        value: r * a + r.square() * b + r.square() * r * c,
    }
}

fn random<S: Scalar>(poly: &MatPoly<S>, rng: &mut SpikeRng) -> Claim<S> {
    let point: Vec<S> = (0..poly.n()).map(|_| rng.scalar()).collect();
    Claim {
        value: poly.eval(&point),
        point,
    }
}

/// An accumulated history: two accumulators and two fresh claims.
fn history<S: Scalar>(poly: &MatPoly<S>, label: &[u8]) -> [Claim<S>; 4] {
    let mut rng = SpikeRng::new(label);
    [
        random(poly, &mut rng),
        fresh(poly, 1, &mut rng),
        random(poly, &mut rng),
        fresh(poly, 3, &mut rng),
    ]
}

/// A Load-funded chain's history: the empty claim and Control's fresh claim
/// in both slots, so every input has `c1 = 1` and zero global padding.
fn control_history<S: Scalar>(poly: &MatPoly<S>, label: &[u8]) -> [Claim<S>; 4] {
    let mut rng = SpikeRng::new(label);
    let control = fresh(poly, 3, &mut rng);
    [
        poly.empty_claim(),
        control.clone(),
        poly.empty_claim(),
        control,
    ]
}

fn mask<S: Scalar>(n: usize, label: &[u8]) -> Vec<S> {
    let mut rng = SpikeRng::new(label);
    (0..n).map(|_| rng.scalar()).collect()
}

struct Fold<S: Scalar> {
    c: UniformCircuit<S>,
    inst: Instance<S>,
    wit: Witness<S>,
    fold: FoldArrays,
}

fn fold_circuit<S: Scalar>(
    poly: &MatPoly<S>,
    claims: &[Claim<S>; 4],
    mask: &[S],
    q: &[S],
) -> Fold<S> {
    let mut w: Wiring<S> = Wiring::default();
    let fam = w.family(0, 1);
    let fold = fold_arrays(&mut w, fam, claims, mask, q);
    fix_coords(&mut w, &fold, 1, &poly.fixed_coords(1));
    fix_coords(&mut w, &fold, 3, &poly.fixed_coords(3));
    expose(&mut w, fam, &fold, 32);
    let (arrays, pi, counts, tables, copies) = w.finish();
    let (c, inst, wit) = UniformCircuit::build_with_copies(
        "masked fold component",
        arrays,
        pi,
        counts,
        tables,
        copies,
        10,
        4,
        b"masked fold component",
    );
    Fold { c, inst, wit, fold }
}

fn filled<S: Scalar>(f: &Fold<S>, ch: &[S]) -> Vec<S> {
    let mut w = f.wit.w.clone();
    let _ = f.c.instantiate(&f.c.shape, ch, Some(&mut w));
    w
}

fn holds<S: Scalar>(f: &Fold<S>, w: Vec<S>, ch: &[S]) -> bool {
    let shape = f.c.shape;
    let rel = f.c.instantiate(&shape, ch, None);
    let io = crate::spartan::io_with_late(&f.inst.io, &f.c.late_slots(), &f.c.late_values(&w));
    let z = crate::r1cs::z_vector(&shape, &Instance { io }, &Witness { w });
    let (az, bz, cz) = rel.abc(&shape, &z);
    (0..1usize << shape.sx).all(|x| az[x] * bz[x] == cz[x])
}

fn witness_row<S: Scalar>(f: &Fold<S>, array: usize, cell: usize, instance: usize) -> usize {
    f.c.cell_index(array, cell, instance) / f.c.shape.cols()
}

/// Proves, verifies and traces one fold: (proof, its beta).
fn prove<C: PastaCurve>(f: &Fold<F<C>>, seed: &[u8]) -> (crate::spartan::Proof<C>, F<C>)
where
    F<C>: Scalar,
{
    let gens = Gens::<C>::new(f.c.shape.cols());
    let mut rng = SpikeRng::new(seed);
    let (proof, _) =
        crate::spartan::prove_circuit(&f.c.shape, &gens, &f.inst, &f.wit, &mut rng, &f.c);
    crate::spartan::verify_circuit(&f.c.shape, &gens, &f.inst, &proof.to_bytes(), &f.c)
        .expect("the masked fold proof verifies");
    let fixed = crate::spartan::fixed_commitments(&f.c.shape, &gens, &f.c);
    let trace = crate::verifier::trace_circuit(
        &f.c.shape,
        &gens,
        &f.inst,
        &proof,
        &[],
        &Link::None,
        &f.c,
        &fixed,
    );
    assert!(
        trace.accepts,
        "the native trace accepts the masked fold proof"
    );
    let beta = trace.circuit.as_ref().expect("circuit extras").phase2[1];
    (proof, beta)
}

#[test]
fn mask_weight_vanishes_exactly_at_the_four_nodes_on_both_fields() {
    fn check<S: Scalar>() {
        let mut rng = SpikeRng::new(b"mask weight nodes");
        for t in 0..4u64 {
            assert_eq!(mask_weight(S::from(t)), S::ZERO, "Z4 vanishes at node {t}");
        }
        assert_eq!(mask_weight(S::from(4)), S::from(24));
        assert_eq!(mask_weight(-S::ONE), S::from(24));
        for _ in 0..64 {
            let t: S = rng.scalar();
            let monomials: S = MASK_WEIGHT_MONOMIALS
                .iter()
                .map(|&(e, c)| signed::<S>(c) * t.pow_vartime([e as u64]))
                .sum();
            assert_eq!(monomials, mask_weight(t), "the monomials are Z4");
            assert_ne!(mask_weight(t), S::ZERO, "Z4 has no other root");
        }
    }
    check::<iroha_pasta::Fp>();
    check::<iroha_pasta::Fq>();
}

#[test]
fn masked_curve_keeps_the_claims_and_q_follows_it_at_the_quartic_degree() {
    fn check<S: Scalar>() {
        let poly = poly::<S>();
        let claims = history(&poly, b"masked curve history");
        let s = mask::<S>(poly.n(), b"masked curve mask");
        let mut rng = SpikeRng::new(b"masked curve points");
        for (t, claim) in claims.iter().enumerate() {
            assert_eq!(
                masked_curve(&claims, &s, S::from(t as u64)),
                claim.point,
                "node {t}"
            );
        }
        assert_eq!(
            poly.degree(),
            CURVE_DEGREE * (2 + poly.x + poly.y + 3 + 1 + 2)
        );
        let q = restrict(&poly, &claims, &s);
        assert_eq!(q.len(), poly.degree() + 1);
        assert_eq!(
            q,
            restrict_pointwise(&poly, &claims, &s),
            "batched = pointwise"
        );
        for (t, claim) in claims.iter().enumerate() {
            assert_eq!(
                horner(&q, S::from(t as u64)),
                claim.value,
                "q passes claim {t}"
            );
        }
        for _ in 0..4 {
            let tau: S = rng.scalar();
            assert_eq!(horner(&q, tau), poly.eval(&masked_curve(&claims, &s, tau)));
        }
        // The mask is the only change: a zero mask is the stock cubic fold.
        let zero = vec![S::ZERO; poly.n()];
        let cubic = restrict(&poly, &claims, &zero);
        let tau: S = rng.scalar();
        assert_eq!(masked_curve(&claims, &zero, tau), curve(&claims, tau));
        assert_eq!(horner(&cubic, tau), poly.eval(&curve(&claims, tau)));
        assert_ne!(cubic, q);
    }
    check::<iroha_pasta::Fp>();
    check::<iroha_pasta::Fq>();
}

#[test]
fn masked_fold_commits_its_mask_before_beta_and_binds_the_published_claim() {
    fn check<C: PastaCurve>()
    where
        F<C>: Scalar,
    {
        let poly = poly::<F<C>>();
        let claims = history(&poly, b"masked fold history");
        let s = mask::<F<C>>(poly.n(), b"masked fold mask");
        let q = restrict(&poly, &claims, &s);
        let f = fold_circuit(&poly, &claims, &s, &q);
        let n = poly.n();
        let phase1 = f.c.phase1_rows(&f.c.shape);
        for j in 0..n {
            assert!(
                witness_row(&f, f.fold.coords, C_M, j) < phase1,
                "mask {j} is first phase"
            );
            assert!(
                witness_row(&f, f.fold.coords, C_G, j) >= phase1,
                "point {j} is second phase"
            );
        }
        let mut rng = SpikeRng::new(b"masked fold challenges");
        let ch = [rng.scalar(), rng.scalar()];
        let w = filled(&f, &ch);
        let output = read_output(&f.c, &f.fold, &w);
        assert_eq!(output, fold_output(&claims, &s, &q, ch[1]));
        assert_eq!(output.point, masked_curve(&claims, &s, ch[1]));
        assert_eq!(
            poly.eval(&output.point),
            output.value,
            "the folded claim holds"
        );
        assert!(holds(&f, w.clone(), &ch), "honest masked fold holds");
        for (array, cell, instance, name) in [
            (f.fold.coords, C_M, 0, "mask"),
            (f.fold.coords, C_M, n - 1, "last mask"),
            (f.fold.coords, C_G, 1, "published coordinate"),
        ] {
            let mut bad = w.clone();
            bad[f.c.cell_index(array, cell, instance)] += F::<C>::ONE;
            assert!(!holds(&f, bad, &ch), "changed {name} refused");
        }
        // One program for every mask: the mask is witness, not key.
        let other = mask::<F<C>>(n, b"other masked fold mask");
        let q2 = restrict(&poly, &claims, &other);
        let f2 = fold_circuit(&poly, &claims, &other, &q2);
        assert_eq!(f.c.program_digest(), f2.c.program_digest());
        let gens = Gens::<C>::new(f.c.shape.cols());
        assert_eq!(
            crate::spartan::fixed_commitments(&f.c.shape, &gens, &f.c),
            crate::spartan::fixed_commitments(&f2.c.shape, &gens, &f2.c),
        );
        assert_ne!(
            read_output(&f2.c, &f2.fold, &filled(&f2, &ch)).point,
            output.point
        );
        // The proof's published claim is the masked point at the proof's own
        // beta, and the native decision accepts it.
        let (proof, beta) = prove::<C>(&f, b"masked fold proof");
        let published = claim_of(&proof.late);
        assert_eq!(published.point, masked_curve(&claims, &s, beta));
        assert!(matrix_accumulator(&poly, &proof.late));
        // The verifier binds every published word, including a coordinate the
        // unmasked fold would have left at zero.
        let padding = 4 + poly.kinds[3].sx;
        assert!(padding < 4 + poly.x, "a global padding coordinate");
        assert_eq!(
            curve(&claims, beta)[padding] - published.point[padding],
            -mask_weight(beta) * s[padding]
        );
        for late in [0, 1, padding, poly.c1_at().unwrap(), n] {
            let mut bytes = proof.to_bytes();
            let at = 32 * (f.c.shape.rows() - f.c.fixed_rows(&f.c.shape) + late);
            let value =
                Option::<F<C>>::from(F::<C>::from_repr(bytes[at..at + 32].try_into().unwrap()))
                    .unwrap()
                    + F::<C>::ONE;
            bytes[at..at + 32].copy_from_slice(&value.to_repr());
            assert!(
                crate::spartan::verify_circuit(&f.c.shape, &gens, &f.inst, &bytes, &f.c).is_err(),
                "changed published word {late} refused"
            );
        }
    }
    check::<iroha_pasta::Eq>();
    check::<iroha_pasta::Ep>();
}

#[test]
fn a_challenge_at_a_node_publishes_an_input_claim_and_nowhere_else() {
    // The relation does not exclude the four nodes: second-phase cells are
    // linear definitions (`logup_phases`), so no row can require `Z4(beta)` to
    // be invertible. There the mask vanishes and the published point is one
    // input claim exactly. A full-width beta (`fs::full_scalar`) lands on a
    // node with probability 8/q on P and 4/p on S.
    fn check<S: Scalar>() {
        let poly = poly::<S>();
        let claims = history(&poly, b"degenerate challenge history");
        let s = mask::<S>(poly.n(), b"degenerate challenge mask");
        let q = restrict(&poly, &claims, &s);
        let f = fold_circuit(&poly, &claims, &s, &q);
        let alpha = S::from(83);
        for node in 0..4u64 {
            let ch = [alpha, S::from(node)];
            let w = filled(&f, &ch);
            let output = read_output(&f.c, &f.fold, &w);
            assert_eq!(
                output.point, claims[node as usize].point,
                "Z4 vanishes at {node}"
            );
            assert!(holds(&f, w, &ch));
        }
        let mut rng = SpikeRng::new(b"off-node challenges");
        for beta in [
            S::from(4),
            -S::ONE,
            S::from(1031),
            rng.scalar(),
            rng.scalar(),
        ] {
            let ch = [alpha, beta];
            let w = filled(&f, &ch);
            let output = read_output(&f.c, &f.fold, &w);
            assert!(holds(&f, w, &ch));
            assert!(claims.iter().all(|c| c.point != output.point));
            assert_ne!(output.point, curve(&claims, beta), "the mask is applied");
        }
    }
    check::<iroha_pasta::Fp>();
    check::<iroha_pasta::Fq>();
}

#[test]
fn the_published_point_is_a_bijection_of_the_mask_for_every_history() {
    fn check<S: Scalar>() {
        let poly = poly::<S>();
        let funded = control_history(&poly, b"funded history");
        let received = history(&poly, b"received history");
        let mut rng = SpikeRng::new(b"bijection");
        let beta: S = rng.scalar();
        let weight = mask_weight(beta);
        let inverse = Option::<S>::from(weight.invert()).unwrap();
        // Without the mask the Load-funded history publishes c1 = 1 and
        // zero global padding (the measured leak).
        let stock = curve(&funded, beta);
        let c1 = poly.c1_at().unwrap();
        assert_eq!(stock[c1], S::ONE);
        assert_eq!(stock[4 + poly.kinds[3].sx], S::ZERO);
        // Every target point is published by exactly one mask under each
        // history, so a uniform mask publishes a uniform point under both.
        for _ in 0..8 {
            let target: Vec<S> = (0..poly.n()).map(|_| rng.scalar()).collect();
            for claims in [&funded, &received] {
                let cubic = curve(claims, beta);
                let s: Vec<S> = target
                    .iter()
                    .zip(&cubic)
                    .map(|(y, c)| (*y - c) * inverse)
                    .collect();
                assert_eq!(masked_curve(claims, &s, beta), target);
                let mut other = s.clone();
                other[c1] += S::ONE;
                assert_ne!(masked_curve(claims, &other, beta), target, "injective");
            }
        }
        let s = mask::<S>(poly.n(), b"funded mask");
        let published = masked_curve(&funded, &s, beta);
        assert_ne!(published[c1], S::ONE);
        assert!(
            published.iter().all(|v| *v != S::ZERO),
            "no coordinate is left at zero"
        );
    }
    check::<iroha_pasta::Fp>();
    check::<iroha_pasta::Fq>();
}

#[test]
fn exact_replay_repeats_bytes_and_a_reused_mask_is_linear_across_attempts() {
    type C = iroha_pasta::Eq;
    let poly = poly::<F<C>>();
    let claims = history(&poly, b"retry history");
    let s = mask::<F<C>>(poly.n(), b"retry mask");
    let q = restrict(&poly, &claims, &s);
    let f = fold_circuit(&poly, &claims, &s, &q);
    // Exact retry: the same witness and prover stream give the same bytes.
    let (first, beta) = prove::<C>(&f, b"attempt one");
    let (again, _) = prove::<C>(&f, b"attempt one");
    assert_eq!(first.to_bytes(), again.to_bytes());
    // New blinds give a new beta. Under one mask both published points lie on
    // the same curve, so attempts must never share a mask.
    let (second, beta2) = prove::<C>(&f, b"attempt two");
    assert_ne!(beta, beta2);
    let (a, b) = (claim_of(&first.late).point, claim_of(&second.late).point);
    assert_ne!(a, b);
    assert_eq!(a, masked_curve(&claims, &s, beta));
    assert_eq!(b, masked_curve(&claims, &s, beta2));
}

#[test]
fn a_second_hop_folds_the_masked_claim_and_the_native_decision_closes_it() {
    type C = iroha_pasta::Eq;
    let poly = poly::<F<C>>();
    let first = history(&poly, b"first hop history");
    let s1 = mask::<F<C>>(poly.n(), b"first hop mask");
    let q1 = restrict(&poly, &first, &s1);
    let (proof1, _) = prove::<C>(&fold_circuit(&poly, &first, &s1, &q1), b"first hop proof");
    let published = claim_of(&proof1.late);
    assert_eq!(poly.eval(&published.point), published.value);
    let mut rng = SpikeRng::new(b"second hop fresh claims");
    let second_hop = |acc: Claim<F<C>>, s: &[F<C>], seed: &[u8]| {
        let mut rng = SpikeRng::new(seed);
        let claims = [
            acc.clone(),
            fresh(&poly, 1, &mut rng),
            acc,
            fresh(&poly, 3, &mut rng),
        ];
        let mut q = restrict(&poly, &claims, s);
        for (t, cl) in claims.iter().enumerate() {
            let off = cl.value - horner(&q, F::<C>::from(t as u64));
            for (e, c) in lagrange4::<F<C>>()[t].iter().enumerate() {
                q[e] += off * c;
            }
        }
        let (proof, _) = prove::<C>(&fold_circuit(&poly, &claims, s, &q), b"second hop proof");
        proof
    };
    let s2 = mask::<F<C>>(poly.n(), b"second hop mask");
    let honest = second_hop(published.clone(), &s2, b"second hop");
    assert!(
        matrix_accumulator(&poly, &honest.late),
        "the recursive claim holds"
    );
    let other = second_hop(
        published.clone(),
        &mask::<F<C>>(poly.n(), b"other mask"),
        b"second hop",
    );
    assert_ne!(claim_of(&honest.late).point, claim_of(&other.late).point);
    // A changed coordinate of the inherited masked claim is a false input:
    // the fold still proves (q bent through it), the native decision refuses.
    let mut forged = published;
    forged.point[rng.scalar::<F<C>>().to_repr()[0] as usize % poly.n()] += F::<C>::ONE;
    let forged = second_hop(forged, &s2, b"second hop");
    assert!(!matrix_accumulator(&poly, &forged.late));
}
