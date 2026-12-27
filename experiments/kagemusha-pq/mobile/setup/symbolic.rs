//! In-circuit version of the reduction to a terminal. This isolated test
//! compares the symbolic output with honest, full-degree evaluations.
//! It excludes upstream checks, commitment authentication and the wallet.
use super::*;
use crate::{B, suite};
use circuit::{Ext, Transcript};
use plonky2::{
    hash::{
        hash_types::HashOutTarget, hashing::PlonkyPermutation, poseidon2::Poseidon2Permutation,
    },
    iop::{generator::generate_partial_witness, witness::WitnessWrite},
};

struct Slot {
    z: Ext,
    shifted_y: [Ext; 2],
    weights: Vec<Ext>,
    rhs: Ext,
    digest: HashOutTarget,
    msg: Vec<Ext>,
}

/// In the parent, z, shifted_y, weights, rhs and the input sponge come
/// from the original affine circuit. Only digest and msg would be new.
fn constrain(b: &mut B, c: &mut Transcript, s: Slot) -> Vec<Ext> {
    let tag: Vec<_> = DOMAIN_TAG
        .iter()
        .copied()
        .map(F::from_canonical_u8)
        .collect();
    c.observe_elements(&b.constants(&tag));
    let eta = c.get_n_extension_challenges(b, 2);
    let check = b.mul_extension(eta[0], eta[1]);
    let _ = b.inverse_extension(check);
    let shifted = b.mul_extension(eta[0], s.shifted_y[0]);
    let shifted = b.mul_add_extension(eta[1], s.shifted_y[1], shifted);
    let gz = b.mul_const_extension(F::primitive_root_of_unity(15), s.z);
    let distinct = b.sub_extension(s.z, gz);
    let _ = b.inverse_extension(distinct);
    c.observe_hash(&s.digest);
    let r = c.get_extension_challenge(b);
    let _ = b.inverse(r.0[1]);
    let [a, h] = [s.z, gz].map(|x| {
        let p = b.sub_extension(r, x);
        b.inverse_extension(p)
    });
    let mut w: Vec<_> = s
        .weights
        .into_iter()
        .map(|v| b.mul_extension(v, a))
        .collect();
    for j in 0..2 {
        w[100 + j] = b.mul_add_extension(eta[j], h, w[100 + j]);
    }
    w.push(b.constant_extension(-E::ONE));
    w.push(b.constant_extension(QuadraticExtension([F::ZERO, -F::ONE])));
    let local = b.mul_extension(a, s.rhs);
    let rhs = b.mul_add_extension(h, shifted, local);
    c.observe_extension_elements(&s.msg[..1]);
    let tau = c.get_extension_challenge(b);
    let one = b.one_extension();
    let shift = b.sub_extension(one, tau);
    let test = b.mul_extension(shift, tau);
    let _ = b.inverse_extension(test);
    let mut carry = blend(b, rhs, s.msg[0], tau);
    let mut col = Vec::new();
    for msg in s.msg[1..WORDS - 1].chunks_exact(2) {
        c.observe_extension_elements(msg);
        let t = c.get_extension_challenge(b);
        col.push(t);
        let twice = b.add_extension(msg[0], msg[0]);
        let endpoint = b.add_extension(twice, msg[1]);
        let slope = b.sub_extension(carry, endpoint);
        let tail = b.mul_add_extension(msg[1], t, slope);
        carry = b.mul_add_extension(tail, t, msg[0]);
        w = w.chunks_exact(2).map(|v| blend(b, v[0], v[1], t)).collect();
    }
    assert_eq!(w.len(), 2);
    let left = s.msg[WORDS - 1];
    let left_term = b.mul_extension(w[0], left);
    let rem = b.sub_extension(carry, left_term);
    let right = b.div_extension(rem, w[1]);
    c.observe_extension_elements(&s.msg[WORDS - 1..]);
    let last = c.get_extension_challenge(b);
    let result = blend(b, left, right, last);
    col.extend([last, tau]);
    let mut normal = one;
    let mut out = Vec::with_capacity(24);
    let mut power = r;
    for _ in 0..15 {
        let factor = b.add_extension(one, power);
        out.push(b.div_extension(power, factor));
        normal = b.mul_extension(normal, factor);
        power = b.mul_extension(power, power);
    }
    out.extend(col);
    out.push(b.div_extension(result, normal));
    out
}

fn blend(b: &mut B, x: Ext, y: Ext, t: Ext) -> Ext {
    let d = b.sub_extension(y, x);
    b.mul_add_extension(d, t, x)
}

fn private(b: &mut B, pw: &mut PartialWitness<F>, values: &[E]) -> Result<Vec<Ext>> {
    let xs = b.add_virtual_extension_targets(values.len());
    pw.set_extension_targets(&xs, values)?;
    Ok(xs)
}

pub(super) fn compare(
    c: &Fs,
    job: &Instance<'_>,
    sh: [E; 2],
    digest: Digest,
    m: &[E; WORDS],
    t: &Terminal,
) -> Result<()> {
    let mut b = B::new(suite::config());
    let mut pw = PartialWitness::new();
    let state = c.clone().compact();
    let state_targets = b.add_virtual_targets(12);
    pw.set_target_arr(&state_targets, state.as_ref())?;
    let mut transcript = Transcript::from_state(Poseidon2Permutation::new(state_targets));
    let d = b.add_virtual_hash();
    pw.set_hash_target(d, digest)?;
    let s = Slot {
        z: private(&mut b, &mut pw, &[job.point[0]])?[0],
        shifted_y: private(&mut b, &mut pw, &sh)?
            .try_into()
            .expect("two shifts"),
        weights: private(&mut b, &mut pw, job.weights)?,
        rhs: private(&mut b, &mut pw, &[job.rhs[0]])?[0],
        digest: d,
        msg: private(&mut b, &mut pw, m)?,
    };
    let symbolic = constrain(&mut b, &mut transcript, s);
    let rows = b.num_gates();
    let data = b.build_with_options::<suite::Config>(false);
    let witness = generate_partial_witness(pw, &data.prover_only, &data.common)?;
    let mut native = t.row.to_vec();
    native.extend(t.col);
    native.push(t.value);
    ensure!(
        witness.get_extension_targets(&symbolic) == native,
        "symbolic MLE endpoint"
    );
    eprintln!("symbolic_endpoint=ok isolated_gates={rows} coordinates=23 values=1");
    Ok(())
}
