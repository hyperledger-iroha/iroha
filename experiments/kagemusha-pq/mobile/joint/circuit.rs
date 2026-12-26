//! Rebuild all 22 coordinates and the terminal answer using only the
//! constrained parent transcript. The native Send verifier additionally
//! checks the WHIR opening. TODO: verify the PCS inside the cycle.
use super::*;

pub(crate) fn statement<F: RichField + Extendable<D>, H: AlgebraicHasher<F>, const D: usize>(
    b: &mut CircuitBuilder<F, D>,
    mut fs: RecursiveChallenger<F, H, D>,
    z: Ext<D>,
    plan: &Plan<Ext<D>>,
    claims: &FriOpeningsTarget<D>,
    root: &[Target; 8],
) -> Vec<Ext<D>> {
    assert_eq!(D, 2);
    assert_eq!(claims.batches.len(), 2);
    assert_eq!(claims.batches[0].values.len(), 126);
    assert_eq!(claims.batches[1].values.len(), 2);
    let domain: Vec<_> = b"KP/JOINT/SUMCHECK/1"
        .iter()
        .copied()
        .map(F::from_canonical_u8)
        .collect();
    fs.observe_elements(&b.constants(&domain));
    fs.observe_elements(root);
    let lambda = fs.get_n_extension_challenges(b, 10);
    let mut y = claims
        .batches
        .iter()
        .flat_map(|batch| batch.values.iter().copied())
        .collect::<Vec<_>>();
    let zero = b.zero_extension();
    let one = b.one_extension();
    let mut w = vec![zero; 128];
    let mut sum = zero;
    assert_eq!(plan.rows.len(), 10);
    for (&a, row) in lambda.iter().zip(&plan.rows) {
        let _ = b.inverse_extension(a);
        let g = row.block;
        let offset = if g.batch == 0 { g.start } else { 126 + g.start };
        let evaluated = y[offset..offset + row.weights.len()]
            .iter()
            .zip(&row.weights)
            .fold(zero, |acc, (&v, &q)| b.mul_add_extension(q, v, acc));
        b.connect_extension(row.value, evaluated);
        sum = b.mul_add_extension(a, row.value, sum);
        for (dst, &q) in w[offset..].iter_mut().zip(&row.weights) {
            *dst = b.mul_add_extension(a, q, *dst);
        }
    }
    let mut point = Vec::new();
    while w.len() > 1 {
        let mut c = [zero; 3];
        for (a, v) in w.chunks_exact(2).zip(y.chunks_exact(2)) {
            let dw = b.sub_extension(a[1], a[0]);
            let dy = b.sub_extension(v[1], v[0]);
            c[0] = b.mul_add_extension(a[0], v[0], c[0]);
            c[1] = b.mul_add_extension(a[1], v[1], c[1]);
            c[2] = b.mul_add_extension(dw, dy, c[2]);
        }
        // c[1] temporarily holds G(1), with c[0] = G(0).
        let check = b.add_extension(c[0], c[1]);
        b.connect_extension(sum, check);
        c[1] = b.sub_extension(c[1], c[0]);
        c[1] = b.sub_extension(c[1], c[2]);
        fs.observe_extension_elements(&c);
        let r = fs.get_extension_challenge(b);
        let next = b.mul_add_extension(r, c[2], c[1]);
        sum = b.mul_add_extension(r, next, c[0]);
        point.push(r);
        for v in [&mut w, &mut y] {
            for j in 0..v.len() / 2 {
                let delta = b.sub_extension(v[2 * j + 1], v[2 * j]);
                v[j] = b.mul_add_extension(r, delta, v[2 * j]);
            }
            v.truncate(v.len() / 2);
        }
    }
    let _ = b.inverse_extension(w[0]);
    let terminal = b.mul_extension(w[0], y[0]);
    b.connect_extension(sum, terminal);
    let mut a = z;
    let mut scale = one;
    let mut coordinates = Vec::new();
    for _ in 0..15 {
        let denom = b.add_extension(one, a);
        let inv = b.inverse_extension(denom);
        coordinates.push(b.mul_extension(a, inv));
        scale = b.mul_extension(scale, denom);
        a = b.square_extension(a);
    }
    let lhs = b.sub_extension(z, one);
    let rhs = b.sub_extension(a, one);
    let _ = b.inverse_extension(rhs);
    let actual = b.mul_extension(scale, lhs);
    b.connect_extension(actual, rhs);
    coordinates.extend(point);
    assert_eq!(coordinates.len(), 22);
    coordinates.push(b.div_extension(y[0], scale));
    coordinates
}
