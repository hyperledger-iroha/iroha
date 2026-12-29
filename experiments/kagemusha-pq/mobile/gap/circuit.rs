//! Test-only public reduction for each slot of the paired sizing circuit.
//! All statement targets are connected to the preceding monetary folds.
//! TODO: constrain the source and split openings before claiming recursion.
use super::*;
use plonky2::iop::{
    challenger::RecursiveChallenger, ext_target::ExtensionTarget, witness::WitnessWrite,
};
type X = ExtensionTarget<2>;

fn denominators(b: &mut B, z: [X; 2]) -> X {
    let nonbase = b.mul(z[0].0[1], z[1].0[1]);
    let mut guard = b.convert_to_ext(nonbase);
    let mut conj = z[0];
    conj.0[1] = b.neg(conj.0[1]);
    for t in [z[0], conj] {
        let delta = b.sub_extension(z[1], t);
        guard = b.mul_extension(guard, delta);
    }
    guard
}

fn equation(b: &mut B, point: &[X; BITS], y: X, z: X, f: X, a: X, guard: &mut X) -> X {
    let one = b.one_extension();
    let mut g = one;
    let mut power = z;
    for &r in point {
        let om = b.sub_extension(one, r);
        let factor = b.mul_add_extension(om, power, r);
        g = b.mul_extension(g, factor);
        power = b.mul_extension(power, power);
    }
    *guard = b.mul_extension(*guard, g);
    let z2 = b.mul_extension(z, z);
    let z3 = b.mul_extension(z2, z);
    let pivot = b.mul_extension(power, z3);
    let upper = b.mul_extension(pivot, z);
    let fg = b.mul_extension(f, g);
    let low = b.mul_add_extension(y, pivot, a);
    let diff = b.sub_extension(fg, low);
    let inv = b.inverse_extension(upper);
    let result = b.mul_extension(diff, inv);
    let check = b.mul_add_extension(upper, result, low);
    b.connect_extension(check, fg);
    result
}

impl Record {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::recursive::whole) fn constrain(
        &self,
        b: &mut B,
        pw: &mut PartialWitness<F>,
        expected: &mut Vec<F>,
        public: &[Target; P],
        source: &[Target; 8],
        point: &[X; BITS],
        y: X,
    ) -> Result<()> {
        let start = b.num_gates();
        let mut fs = RecursiveChallenger::<F, H, 2>::new(b);
        for &byte in DOMAIN {
            fs.observe_element(b.constant(F::from_canonical_u8(byte)));
        }
        fs.observe_elements(public);
        fs.observe_elements(source);
        fs.observe_extension_elements(point);
        fs.observe_extension_element(y);
        for limb in self.packet.seal {
            let id = b.add_virtual_target();
            b.range_check(id, 48);
            pw.set_target(id, limb)?;
            fs.observe_element(id);
            b.register_public_input(id);
            expected.push(limb);
        }
        let z = from_fn(|_| fs.get_extension_challenge(b));
        let mut guard = denominators(b, z);
        for (i, t) in z.into_iter().enumerate() {
            let f = b.add_virtual_extension_target();
            let a = b.add_virtual_extension_target();
            pw.set_extension_target(f, self.packet.f[i])?;
            pw.set_extension_target(a, self.packet.a[i])?;
            let upper = equation(b, point, y, t, f, a, &mut guard);
            for (x, e) in [
                (t, self.z[i]),
                (f, self.packet.f[i]),
                (a, self.packet.a[i]),
                (upper, self.b[i]),
            ] {
                b.register_public_inputs(&x.0);
                expected.extend(e.0);
            }
        }
        let inv = b.inverse_extension(guard);
        let test = b.mul_extension(guard, inv);
        let one = b.one_extension();
        b.connect_extension(test, one);
        eprintln!(
            "gap_slot extra_gates={} points=2 pending_evaluations=6 authentication_pending=true",
            b.num_gates() - start
        );
        Ok(())
    }
}
