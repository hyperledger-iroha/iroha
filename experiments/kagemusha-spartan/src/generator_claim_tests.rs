use super::*;
use crate::{
    full::{NODE_DOMAIN, Pool, Wiring, constant_entries},
    points::{IdentityPoints, PointsBuilder},
    r1cs::{Circuit, Instance, Witness},
    uniform::{Array, UniformCircuit, constant, link, own, plus},
};
use iroha_pasta::{Ep as Pallas, Eq as Vesta};

fn sources<C: PastaCurve>(gens: &Gens<C>, k: usize) -> Vec<Claim<C>> {
    (0..SOURCE_COUNT)
        .map(|j| {
            let us = (0..k)
                .map(|i| F::<C>::from((3 + i + j * 7) as u64))
                .collect::<Vec<_>>();
            let g = msm_public::<C>(&s_vector(&us), &gens.g[..1 << k], MemoryBudget::DEFAULT)
                .unwrap()
                .to_affine();
            Claim { us, g }
        })
        .collect()
}

#[test]
fn weighted_sources_match_the_full_tensor() {
    fn check<S: PrimeField + Zeroize>() {
        for k in 0..10 {
            let mut actual = vec![S::from(7); 1 << k];
            let mut expected = actual.clone();
            for source in 0..SOURCE_COUNT {
                let mut us: Vec<S> = (0..k)
                    .map(|i| S::from((3 + i + 7 * source) as u64))
                    .collect();
                if source == 0 && k > 0 {
                    us[k / 2] = S::ZERO;
                }
                let weight = S::from(source as u64 + 1);
                add_weighted_source(&mut actual, &us, weight);
                for (value, factor) in expected.iter_mut().zip(s_vector(&us)) {
                    *value += weight * factor;
                }
                assert_eq!(actual, expected);
            }
        }
    }
    check::<iroha_pasta::Fp>();
    check::<iroha_pasta::Fq>();
}

fn native<C: PastaCurve>()
where
    F<C>: Scalar,
{
    let gens = Gens::<C>::new(16);
    let relation = [23; 32];
    let input = sources(&gens, 4);
    for change_point in [false, true] {
        let mut repeated = input.clone();
        repeated[2] = repeated[0].clone();
        if change_point {
            repeated[2].g = repeated[1].g;
        } else {
            repeated[2].us = repeated[1].us.clone();
        }
        assert!(matches!(
            prove_with_rng(
                &gens,
                relation,
                repeated,
                &mut SpikeRng::new(b"distinct claim")
            ),
            Err("wallet predecessor generator claim")
        ));
    }
    let (a, ta) = prove_with_rng(
        &gens,
        relation,
        input.clone(),
        &mut SpikeRng::new(b"generator private mask A"),
    )
    .unwrap();
    let (b, _) = prove_with_rng(
        &gens,
        relation,
        input,
        &mut SpikeRng::new(b"generator private mask B"),
    )
    .unwrap();
    assert!(verify(&gens, relation, &a));
    assert!(verify(&gens, relation, &b));
    assert_ne!(
        a.output.g, b.output.g,
        "fresh mask hides predecessor fingerprint"
    );
    assert_ne!(a.output.us, b.output.us);
    assert_eq!(ta.shared.len(), ta.layout.len);
    let mut wrong_relation = relation;
    wrong_relation[0] ^= 1;
    assert!(!verify(&gens, wrong_relation, &a));
    for case in 0..6 {
        let mut bad = a.clone();
        match case {
            0 => bad.sources[0].g = (C::from(bad.sources[0].g) + C::from(gens.h)).to_affine(),
            1 => bad.sources[1].us[0] += F::<C>::ONE,
            2 => bad.masks[1] += F::<C>::ONE,
            3 => bad.c += F::<C>::ONE,
            4 => bad.output.us[0] += F::<C>::ONE,
            _ => bad.output.g = (C::from(bad.output.g) + C::from(gens.h)).to_affine(),
        };
        assert!(!verify(&gens, relation, &bad), "tamper {case}");
    }
}
#[test]
fn exact_private_generator_fold_native_both_curves() {
    native::<Pallas>();
    native::<Vesta>();
}
#[test]
fn private_predecessor_schedules_match_the_complete_four_source_fold() {
    fn check<C: PastaCurve>()
    where
        F<C>: Scalar,
    {
        // Leave rounds after the four leading challenges so that both the
        // folded generator and every subsequent transcript message are tested.
        let gens = Gens::<C>::new(64);
        let claims = sources(&gens, 6);
        let relation = [17; 32];
        let purpose = b"compare complete private fold";
        let entropy = ProofEntropy::fresh().unwrap();
        let unsupported = gens.prefix(15);
        assert!(matches!(
            prove_predecessors(
                &unsupported,
                relation,
                [claims[0].clone(), claims[1].clone()],
                None,
                &entropy,
                purpose,
                None,
            ),
            Err("generator source dimension")
        ));
        for joined in [false, true] {
            let incoming = joined.then_some([claims[2].us.as_slice(), claims[3].us.as_slice()]);
            let parents = [claims[0].clone(), claims[1].clone()];
            let (actual, actual_trace) = prove_predecessors(
                &gens,
                relation,
                parents.clone(),
                incoming,
                &entropy,
                purpose,
                None,
            )
            .unwrap();
            let all = if joined {
                claims.clone()
            } else {
                parents.iter().chain(&parents).cloned().collect()
            };
            let (complete, _) = prove(&gens, relation, all.clone(), &entropy, purpose).unwrap();
            assert_eq!(actual.lr, complete.lr);
            // At depth zero every round uses its full coefficient halves
            // and reduces the basis once, independently of the block kernel.
            let (expected, expected_trace) =
                prove_with_rng_at(&gens, relation, all, 0, &mut entropy.stream(purpose)).unwrap();
            assert_eq!(actual_trace.shared, expected_trace.shared);
            assert_eq!(actual_trace.challenges, expected_trace.challenges);
            assert_eq!(actual.masks, expected.masks);
            assert_eq!(actual.d, expected.d);
            assert_eq!(actual.lr, expected.lr);
            assert_eq!(actual.c, expected.c);
            assert_eq!(actual.output.us, expected.output.us);
            assert_eq!(actual.output.g, expected.output.g);
            assert!(verify(&gens, relation, &actual));
            let [mut wrong, other] = parents;
            wrong.g = other.g;
            assert!(matches!(
                prove_predecessors(
                    &gens,
                    relation,
                    [wrong, other],
                    incoming,
                    &entropy,
                    purpose,
                    None
                ),
                Err("wallet predecessor generator claim")
            ));
        }
    }
    check::<Pallas>();
    check::<Vesta>();
}

fn holds<S: Scalar + PoseidonField>(b: &(UniformCircuit<S>, Instance<S>, Witness<S>)) -> bool {
    let mut v = b.2.w.clone();
    let rel =
        b.0.instantiate(&b.0.shape, &[S::from(31), S::from(47)], Some(&mut v));
    let z = crate::r1cs::z_vector(&b.0.shape, &b.1, &Witness { w: v });
    let (a, b, c) = rel.abc(&b.0.shape, &z);
    a.into_iter().zip(b).zip(c).all(|((a, b), c)| a * b == c)
}
fn shared_array<S: Scalar>(w: &mut Wiring<S>, family: usize, values: &[u128]) -> usize {
    let n = values.len().next_power_of_two();
    let mut v = values.iter().map(|v| S::from_u128(*v)).collect::<Vec<_>>();
    v.resize(n, S::ZERO);
    w.push(Array {
        name: "generator test shared",
        family,
        rho: n.ilog2() as usize,
        r_count: values.len(),
        fixed: false,
        lookups: vec![],
        widths: vec![128],
        rows: vec![],
        values: vec![v],
    })
}
fn public<S: Scalar>(w: &mut Wiring<S>, family: usize, sources: Vec<(usize, usize, usize)>) {
    let mut used = 0;
    while used < sources.len() {
        let offset = 4 + used;
        let count =
            (1usize << offset.trailing_zeros()).min(1usize << (sources.len() - used).ilog2());
        let ports = &sources[used..used + count];
        let vals = ports
            .iter()
            .map(|(a, c, r)| w.arrays[*a].values[*c][*r])
            .collect();
        let io = w.push(Array {
            name: "generator public component binding",
            family,
            rho: count.ilog2() as usize,
            r_count: count,
            fixed: false,
            lookups: vec![],
            widths: vec![255],
            rows: vec![],
            values: vec![vals],
        });
        w.io_arrays.push((io, offset));
        w.push(Array {
            name: "generator public component links",
            family,
            rho: 0,
            r_count: 1,
            fixed: false,
            lookups: vec![],
            widths: vec![],
            values: vec![],
            rows: ports
                .iter()
                .enumerate()
                .map(|(i, (a, c, r))| {
                    [
                        plus(
                            &link(*a, *c, vec![Some(*r)], S::ONE),
                            &link(io, 0, vec![Some(i)], -S::ONE),
                        ),
                        constant(vec![S::ONE]),
                        vec![],
                    ]
                })
                .collect(),
        });
        used += count;
    }
}
fn scalar<C: PastaCurve>()
where
    F<C>: Scalar + PoseidonField,
{
    let gens = Gens::<C>::new(16);
    let (fold, tr) = prove_with_rng(
        &gens,
        [23; 32],
        sources(&gens, 4),
        &mut SpikeRng::new(b"generator scalar circuit"),
    )
    .unwrap();
    let mut w = Wiring::<F<C>>::default();
    let f = w.family(0, 1);
    let shared = shared_array(&mut w, f, &tr.shared);
    let ports = append_scalar(&mut w, f, shared, 0, &fold, &tr);
    assert_eq!(ports.sources.len(), 4);
    let mut public_sources = (0..tr.shared.len())
        .map(|i| (shared, 0, i))
        .collect::<Vec<_>>();
    public_sources.extend(ports.output);
    public(&mut w, f, public_sources);
    let (a, p, n, t, c) = w.finish();
    let built = UniformCircuit::build_with_copies(
        "generator scalar",
        a,
        p,
        n,
        t,
        c,
        12,
        1024,
        b"generator scalar circuit",
    );
    assert!(holds(&built));
    // A shared gamma chosen independently of its exact mask recurrence must fail.
    let mut bad = tr.clone();
    bad.shared[tr.layout.gamma] ^= 1;
    let mut w = Wiring::<F<C>>::default();
    let f = w.family(0, 1);
    let shared = shared_array(&mut w, f, &bad.shared);
    assert!(
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| append_scalar(
            &mut w, f, shared, 0, &fold, &bad
        )))
        .is_err()
    );
}
#[test]
fn exact_private_generator_fold_scalar_both_curves() {
    scalar::<Pallas>();
    scalar::<Vesta>();
}
fn points<C, D>()
where
    C: PastaCurve,
    D: PastaCurve<ScalarExt = C::Base>,
    C::Base: Scalar + PoseidonField,
    F<C>: Scalar,
    D::Base: Scalar + PoseidonField,
{
    let gens = Gens::<C>::new(8);
    let (fold, tr) = prove_with_rng(
        &gens,
        [23; 32],
        sources(&gens, 3),
        &mut SpikeRng::new(b"generator points circuit"),
    )
    .unwrap();
    // The private fold needs the native identity rule; a builder that chose
    // hard-slot strictness cannot host it.
    let strict = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut w = Wiring::<C::Base>::default();
        let f = w.family(0, 1);
        let e_out = w.reserve();
        let e_v = w.reserve();
        let e_zero = constant_entries(&mut w, f, "zero", &[vec![C::Base::ZERO]]);
        let mut pool = Pool::new(C::Base::from(NODE_DOMAIN));
        let mut pb = PointsBuilder::<C>::new(&mut w, e_out, e_v, e_zero, IdentityPoints::Refused);
        let _ = pb.generator_fold(&mut pool, &gens, &fold, &tr, 0);
    }));
    let why = strict.expect_err("a strict builder refuses the generator fold");
    assert!(
        why.downcast_ref::<String>().is_some_and(
            |m| m.contains("the private generator fold follows the native identity rule")
        ),
        "refused for its identity rule"
    );
    let mut fingerprint = None;
    for case in 0..4 {
        let original = match case {
            0 => fold.sources[0].g,
            1 => (C::from(fold.sources[0].g) + C::from(gens.h)).to_affine(),
            2 => C::identity().to_affine(),
            _ => fold.sources[0].g,
        };
        let mut tr = tr.clone();
        if case == 3 {
            // Same exact point under the field join, different integer limbs:
            // without canonicality this could falsify a limb-wise inherited
            // claim comparison and burn an otherwise valid incoming payment.
            let (x, _): (C::Base, C::Base) = Option::from(fold.sources[0].g.coordinates()).unwrap();
            let alias = num_bigint::BigUint::from_bytes_le(&x.to_repr())
                + num_bigint::BigUint::from_bytes_le(&(-C::Base::ONE).to_repr())
                + 1u32;
            let mut bytes = alias.to_bytes_le();
            bytes.resize(32, 0);
            let at = tr.layout.source(0);
            tr.shared[at] = u128::from_le_bytes(bytes[..16].try_into().unwrap());
            tr.shared[at + 1] = u128::from_le_bytes(bytes[16..].try_into().unwrap());
        }
        let mut values = tr.shared.clone();
        push_point::<C>(&mut values, original);
        let mut w = Wiring::<C::Base>::default();
        let f = w.family(0, 1);
        let e_out = w.reserve();
        let e_v = w.reserve();
        let e_zero = constant_entries(&mut w, f, "zero", &[vec![C::Base::ZERO]]);
        let mut pool = Pool::new(C::Base::from(NODE_DOMAIN));
        let mut pb = PointsBuilder::<C>::new(&mut w, e_out, e_v, e_zero, IdentityPoints::Native);
        let token = pb.generator_fold(&mut pool, &gens, &fold, &tr, 0);
        let equal = pb.generator_source_equals_inherited(
            &token,
            0,
            original,
            std::array::from_fn(|i| tr.shared.len() + i),
        );
        let shared = shared_array(&mut w, f, &values);
        let n = values.len().next_power_of_two();
        w.set_export(e_v, shared, vec![own(0, n)]);
        pool.build(&mut w, e_out, &mut SpikeRng::new(b"generator points pool"));
        let idx = pb.build(&mut w, f, shared, true);
        let verdict = equal.validity(&idx);
        assert_eq!(
            w.arrays[verdict.0].values[verdict.1][verdict.2],
            C::Base::from((case == 0 || case == 3) as u64)
        );
        let mut public_sources = vec![verdict];
        public_sources.extend((0..values.len()).map(|i| (shared, 0, i)));
        public(&mut w, f, public_sources);
        let (a, p, n, t, c) = w.finish();
        let built = UniformCircuit::build_with_copies(
            "generator points",
            a,
            p,
            n,
            t,
            c,
            13,
            1024,
            b"generator points circuit",
        );
        if case == 3 {
            assert!(
                !holds(&built),
                "x+p coordinate aliases must be unsatisfiable"
            );
            continue;
        }
        assert!(holds(&built));
        let mut h = blake3::Hasher::new();
        for a in 0..built.0.arrays.len() {
            for (m, r, k, v) in built
                .0
                .entries_of(&[C::Base::from(31), C::Base::from(47)], Some(a))
            {
                for i in [m, r, k] {
                    h.update(&(i as u64).to_le_bytes());
                }
                h.update(v.to_repr().as_ref());
            }
        }
        let hash = *h.finalize().as_bytes();
        if let Some(want) = fingerprint {
            assert_eq!(hash, want, "same VK for equality/inequality/identity");
        } else {
            fingerprint = Some(hash);
        }
        let outer = Gens::<D>::new(built.0.shape.cols());
        let start = std::time::Instant::now();
        eprintln!(
            "private generator fold proof case {case}: shape={:?}, memory={:?}",
            built.0.shape,
            built.0.proving_memory_accounting()
        );
        let (proof, _) = crate::spartan::prove_circuit(
            &built.0.shape,
            &outer,
            &built.1,
            &built.2,
            &mut SpikeRng::new(b"generator points outer proof"),
            &built.0,
        );
        assert!(
            crate::spartan::verify_circuit(
                &built.0.shape,
                &outer,
                &built.1,
                &proof.to_bytes(),
                &built.0
            )
            .is_ok()
        );
        eprintln!(
            "private generator fold proof case {case} verified in {:?}",
            start.elapsed()
        );
        let mut forged = built.1.clone();
        forged.io[4] = C::Base::ONE - forged.io[4];
        assert!(
            crate::spartan::verify_circuit(
                &built.0.shape,
                &outer,
                &forged,
                &proof.to_bytes(),
                &built.0
            )
            .is_err()
        );
    }
}
#[test]
fn exact_private_generator_fold_points_pallas() {
    points::<Pallas, Vesta>();
}
#[test]
fn exact_private_generator_fold_points_vesta() {
    points::<Vesta, Pallas>();
}

/// Component-only isolation of the final generator decision. This is not an
/// authenticated monetary lineage: both component proofs honestly satisfy the
/// same folding relation, whose exported claim still needs a native MSM check.
fn independent_decision<C, D>()
where
    C: PastaCurve,
    D: PastaCurve<ScalarExt = C::Base>,
    C::Base: Scalar + PoseidonField,
    F<C>: Scalar + PoseidonField,
    D::Base: Scalar + PoseidonField,
{
    let gens = Gens::<C>::new(8);
    let relation = [29; 32];
    let (honest, honest_trace) = prove_with_rng(
        &gens,
        relation,
        sources(&gens, 3),
        &mut SpikeRng::new(b"generator independent decision"),
    )
    .unwrap();
    assert!(verify(&gens, relation, &honest));
    // Preserve every committed input, mask, point and Fiat-Shamir challenge.
    // The final output G is deferred, so an adversary can solve the last group
    // equation for a different nonzero c without knowing any discrete log.
    let mut forged = honest.clone();
    forged.c = if honest.c == F::<C>::ONE {
        F::<C>::from(2)
    } else {
        F::<C>::ONE
    };
    let mut folded =
        honest_trace.commitment + C::from(gens.u) * (honest_trace.value * honest_trace.zeta);
    for ((l, r), u) in honest.lr.iter().zip(&honest.output.us) {
        folded = folded * u + C::from(*l) * u.square() + C::from(*r);
    }
    forged.output.g = ((folded
        - C::from(gens.u) * (forged.c * honest_trace.b_final * honest_trace.zeta)
        - C::from(gens.h) * honest_trace.gamma)
        * forged.c.invert().unwrap())
    .to_affine();
    let forged_trace = trace(&gens, relation, &forged)
        .expect("the exact transcript and every folding equation accept");
    assert_eq!(forged.output.us, honest.output.us);
    assert_eq!(forged_trace.digest, honest_trace.digest);
    assert_eq!(forged_trace.challenges, honest_trace.challenges);
    assert!(
        !decide(&gens, &forged.output),
        "only the final MSM exposes the false claim"
    );
    assert!(!verify(&gens, relation, &forged));

    let mut scalar_program = None;
    let mut point_program = None;
    let mut scalar_key = None;
    let mut point_key = None;
    for (case, fold, tr) in [
        ("honest", &honest, &honest_trace),
        ("false", &forged, &forged_trace),
    ] {
        let mut w = Wiring::<F<C>>::default();
        let family = w.family(0, 1);
        let shared = shared_array(&mut w, family, &tr.shared);
        let ports = append_scalar(&mut w, family, shared, 0, fold, tr);
        let mut public_sources = (0..tr.shared.len())
            .map(|i| (shared, 0, i))
            .collect::<Vec<_>>();
        public_sources.extend(ports.output);
        public(&mut w, family, public_sources);
        let (a, p, n, t, c) = w.finish();
        let built = UniformCircuit::build_with_copies(
            "generator decision scalar",
            a,
            p,
            n,
            t,
            c,
            12,
            1024,
            b"generator decision scalar",
        );
        let scalar_gens = Gens::<C>::new(built.0.shape.cols());
        let digest = built.0.program_digest();
        let fixed = crate::spartan::fixed_commitments(&built.0.shape, &scalar_gens, &built.0);
        if let Some(expected) = &scalar_program {
            assert_eq!(
                &digest, expected,
                "same exact scalar program for true/false accumulator"
            );
            assert_eq!(scalar_key.as_ref().unwrap(), &fixed, "same scalar fixed VK");
        } else {
            scalar_program = Some(digest);
            scalar_key = Some(fixed);
        }
        let (proof, _) = crate::spartan::prove_circuit(
            &built.0.shape,
            &scalar_gens,
            &built.1,
            &built.2,
            &mut SpikeRng::new(b"generator decision scalar proof"),
            &built.0,
        );
        assert!(
            crate::spartan::verify_circuit(
                &built.0.shape,
                &scalar_gens,
                &built.1,
                &proof.to_bytes(),
                &built.0,
            )
            .is_ok(),
            "{case}: honest scalar proof verifies independently of final MSM"
        );
        drop(built);

        let mut w = Wiring::<C::Base>::default();
        let family = w.family(0, 1);
        let e_out = w.reserve();
        let e_v = w.reserve();
        let e_zero = constant_entries(&mut w, family, "zero", &[vec![C::Base::ZERO]]);
        let mut pool = Pool::new(C::Base::from(NODE_DOMAIN));
        let mut points =
            PointsBuilder::<C>::new(&mut w, e_out, e_v, e_zero, IdentityPoints::Native);
        let output = points.generator_fold(&mut pool, &gens, fold, tr, 0);
        let mut shared_values = tr.shared.clone();
        push_point::<C>(&mut shared_values, fold.sources[0].g);
        let source_equality = points.generator_source_equals_inherited(
            &output,
            0,
            fold.sources[0].g,
            std::array::from_fn(|i| tr.shared.len() + i),
        );
        let shared = shared_array(&mut w, family, &shared_values);
        w.set_export(
            e_v,
            shared,
            vec![own(0, shared_values.len().next_power_of_two())],
        );
        pool.build(
            &mut w,
            e_out,
            &mut SpikeRng::new(b"generator decision points pool"),
        );
        let built_points = points.build(&mut w, family, shared, true);
        let mut public_sources = (0..shared_values.len())
            .map(|i| (shared, 0, i))
            .collect::<Vec<_>>();
        public_sources.extend(output.output(&built_points));
        public_sources.push(source_equality.validity(&built_points));
        public(&mut w, family, public_sources);
        let (a, p, n, t, c) = w.finish();
        let built = UniformCircuit::build_with_copies(
            "generator decision points",
            a,
            p,
            n,
            t,
            c,
            13,
            1024,
            b"generator decision points",
        );
        let point_gens = Gens::<D>::new(built.0.shape.cols());
        let digest = built.0.program_digest();
        let fixed = crate::spartan::fixed_commitments(&built.0.shape, &point_gens, &built.0);
        if let Some(expected) = &point_program {
            assert_eq!(
                &digest, expected,
                "same exact point program for true/false accumulator"
            );
            assert_eq!(point_key.as_ref().unwrap(), &fixed, "same point fixed VK");
        } else {
            point_program = Some(digest);
            point_key = Some(fixed);
        }
        let (proof, _) = crate::spartan::prove_circuit(
            &built.0.shape,
            &point_gens,
            &built.1,
            &built.2,
            &mut SpikeRng::new(b"generator decision points proof"),
            &built.0,
        );
        assert!(
            crate::spartan::verify_circuit(
                &built.0.shape,
                &point_gens,
                &built.1,
                &proof.to_bytes(),
                &built.0,
            )
            .is_ok(),
            "{case}: honest point proof verifies independently of final MSM"
        );
    }
}

#[test]
fn inherited_generator_decision_is_independent_of_component_proofs_both_curves() {
    independent_decision::<Pallas, Vesta>();
    independent_decision::<Vesta, Pallas>();
}
