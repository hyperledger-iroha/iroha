//! Constrain all eight folds of the padded table inside a parent.
use super::circuit::{Ext, Transcript};
use super::padding::{MASK, SIZE, TAG, index};
use super::*;
use crate::B;
use plonky2::plonk::paired::round;

pub(super) fn bind(b: &mut B, c: &mut Transcript, plan: &tensor::Plan<Ext>, y: &[Ext]) {
    let tag = TAG
        .iter()
        .copied()
        .map(F::from_canonical_u8)
        .collect::<Vec<_>>();
    c.observe_elements(&b.constants(&tag));
    let zero = b.zero_extension();
    let one = b.one_extension();
    let mut w = vec![zero; SIZE];
    let mut sum = zero;
    for (i, value) in plan.values().into_iter().enumerate() {
        let a = c.get_extension_challenge(b);
        let _ = b.inverse_extension(a);
        let (batch, start, row) = plan.functional(i);
        let at = 126 * batch + start;
        for (dst, &r) in w[at..at + row.len()].iter_mut().zip(row) {
            *dst = b.mul_add_extension(a, r, *dst);
        }
        sum = b.mul_add_extension(a, value, sum);
    }
    let mut d = zero;
    for j in 0..MASK {
        d = b.mul_add_extension(w[index(j)], y[SIZE + j], d);
    }
    c.observe_extension_elements(&[d]);
    let t = c.get_extension_challenge(b);
    let scale = b.sub_extension(one, t);
    let den = b.mul_extension(t, scale);
    let _ = b.inverse_extension(den);
    let delta = b.sub_extension(d, sum);
    sum = b.mul_add_extension(t, delta, sum);
    let mut ys = y[..SIZE]
        .iter()
        .map(|&v| b.mul_extension(scale, v))
        .collect::<Vec<_>>();
    for j in 0..MASK {
        let k = index(j);
        ys[k] = b.mul_add_extension(t, y[SIZE + j], ys[k]);
    }
    while w.len() > 1 {
        let r = b.add_virtual_extension_target();
        let [a, l, q] = round(b, &mut w, &mut ys, r);
        let two = b.add_extension(a, a);
        let end = b.add_extension(q, l);
        let check = b.add_extension(two, end);
        b.connect_extension(sum, check);
        c.observe_extension_elements(&[a, q]);
        let challenge = c.get_extension_challenge(b);
        b.connect_extension(r, challenge);
        let slope = b.mul_add_extension(r, q, l);
        sum = b.mul_add_extension(r, slope, a);
    }
    let _ = b.inverse_extension(w[0]);
    let expected = b.mul_extension(w[0], ys[0]);
    b.connect_extension(expected, sum);
    c.observe_extension_elements(&[ys[0]]);
}
