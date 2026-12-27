//! Equivalence of the public opening equation to the IPA's recursive group fold.

use std::{hint::black_box, time::Instant};

use super::*;
use iroha_pasta::{Ep, Eq};

struct Equation<C: PastaCurve> {
    gens: Gens<C>,
    proof: IpaProof<C>,
    us: Vec<F<C>>,
    p: Aff<C>,
    kappa: F<C>,
    b_final: F<C>,
    zeta: F<C>,
    c: F<C>,
}

impl<C: PastaCurve> Equation<C> {
    fn new(rounds: usize) -> Self {
        let gens = Gens::<C>::new(2 * rounds + 2);
        let mut rng = SpikeRng::new(b"opening differential");
        let mut t = Transcript::<C>::new(b"opening differential");
        let p = gens.g[0];
        let kappa = rng.scalar();
        let zeta = begin(&mut t, &p, &kappa);
        let lr: Vec<_> = gens.g[2..].chunks_exact(2).map(|a| (a[0], a[1])).collect();
        let us = lr
            .iter()
            .map(|(l, r)| {
                t.point(b"ipa/L", l);
                t.point(b"ipa/R", r);
                t.endo_challenge(b"ipa/u")
            })
            .collect();
        let proof = IpaProof {
            lr,
            g_final: gens.g[1],
            a: gens.u,
            z1: rng.scalar(),
            z2: rng.scalar(),
        };
        t.point(b"ipa/G", &proof.g_final);
        t.point(b"ipa/A", &proof.a);
        Self {
            gens,
            proof,
            us,
            p,
            kappa,
            b_final: rng.scalar(),
            zeta,
            c: t.endo_challenge(b"ipa/c"),
        }
    }

    fn horner(&self) -> C {
        let u_point = C::from(self.gens.u) * self.zeta;
        let mut folded = C::from(self.p) + u_point * self.kappa;
        for (&u, &(l, r)) in self.us.iter().zip(&self.proof.lr) {
            folded = folded * u + C::from(l) * u.square() + C::from(r);
        }
        let response = (C::from(self.proof.g_final) + u_point * self.b_final) * self.proof.z1
            + C::from(self.gens.h) * self.proof.z2;
        response - folded * self.c
    }

    fn glv(&self) -> C {
        opening_commitment(
            &self.gens,
            self.p,
            self.kappa,
            &self.proof,
            &self.us,
            self.b_final,
            self.zeta,
            self.c,
        )
    }
}

#[test]
fn public_opening_glv_matches_horner() {
    fn check<C: PastaCurve>() {
        for rounds in [0, 1, 3, 13, 18] {
            let mut eq = Equation::<C>::new(rounds);
            assert_eq!(eq.glv(), eq.horner());
            if rounds > 0 {
                eq.us[rounds / 2] = F::<C>::ZERO;
                assert_eq!(eq.glv(), eq.horner());
                eq.us[rounds / 2] = SpikeRng::new(b"full-width fold").scalar();
                assert_eq!(eq.glv(), eq.horner());
            }
            eq.c = F::<C>::ZERO;
            assert_eq!(eq.glv(), eq.horner());
        }
    }
    check::<Ep>();
    check::<Eq>();
}

#[test]
fn public_opening_and_generator_decisions_both_reject() {
    fn check<C: PastaCurve>() {
        let gens = Gens::<C>::new(8);
        let mut other = gens.g.to_vec();
        other[0] = gens.u;
        let other = Gens {
            g: other.into(),
            h: gens.h,
            u: gens.u,
        };
        // A zero vector commits to the same p under either basis. A proof
        // made with the substituted first base still satisfies its Schnorr
        // equation, so only the independent generator decision rejects it.
        let mut rng = SpikeRng::new(b"opening decisions");
        let blind: F<C> = rng.scalar();
        let p = C::from(gens.h) * blind;
        let transcript = || Transcript::<C>::new(b"opening decisions");
        let proof = prove(
            &other,
            &mut transcript(),
            &p,
            vec![F::<C>::ZERO; 8],
            vec![F::<C>::ZERO; 8],
            F::<C>::ZERO,
            blind,
            &mut rng,
            &[],
            |_| F::<C>::ZERO,
        );
        let verify_under = |basis: &Gens<C>, proof: &IpaProof<C>| {
            verify::<C, ()>(
                basis,
                &mut transcript(),
                &p,
                8,
                F::<C>::ZERO,
                proof,
                &[],
                |_| F::<C>::ZERO,
            )
        };
        assert!(verify_under(&other, &proof).is_ok());
        assert_eq!(
            verify_under(&gens, &proof).unwrap_err(),
            "ipa: folded generator"
        );
        let mut bad = proof.clone();
        bad.z1 += F::<C>::ONE;
        assert_eq!(verify_under(&gens, &bad).unwrap_err(), "ipa: final opening");
        bad = proof;
        bad.a = C::identity().to_affine();
        assert_eq!(
            verify_under(&gens, &bad).unwrap_err(),
            "ipa: identity commitment"
        );
    }
    check::<Ep>();
    check::<Eq>();
}

#[test]
#[ignore = "release timing of the public opening equation"]
fn measure_public_opening_glv() {
    fn check<C: PastaCurve>(rounds: usize) {
        let eq = Equation::<C>::new(rounds);
        assert_eq!(eq.horner(), eq.glv());
        let time = |f: &dyn Fn() -> C| {
            let start = Instant::now();
            let cpu = crate::prof::process_cpu_seconds();
            black_box(f());
            let cpu_us = ((crate::prof::process_cpu_seconds() - cpu) * 1e6).round() as u64;
            (start.elapsed().as_micros(), cpu_us)
        };
        let (mut old, mut new) = (Vec::new(), Vec::new());
        for i in 0..31 {
            if i % 2 == 0 {
                old.push(time(&|| eq.horner()));
                new.push(time(&|| eq.glv()));
            } else {
                new.push(time(&|| eq.glv()));
                old.push(time(&|| eq.horner()));
            }
        }
        old.sort_unstable();
        new.sort_unstable();
        eprintln!(
            "{} {rounds} rounds, median of 31: Horner {} us wall, GLV {} us wall",
            C::CURVE_ID,
            old[15].0,
            new[15].0
        );
        old.sort_unstable_by_key(|time| time.1);
        new.sort_unstable_by_key(|time| time.1);
        eprintln!(
            "{} {rounds} rounds, median of 31: Horner {} us CPU, GLV {} us CPU",
            C::CURVE_ID,
            old[15].1,
            new[15].1
        );
    }
    for rounds in [13, 18] {
        check::<Ep>(rounds);
        check::<Eq>(rounds);
    }
}
