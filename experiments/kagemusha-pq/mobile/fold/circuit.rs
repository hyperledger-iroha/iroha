//! Check the public reduction in each parent. The transposed
//! coefficients below enter the same FRI oracle check as all other claims.
use super::*;

pub(crate) fn statement<F: RichField + Extendable<D>, H: AlgebraicHasher<F>, const D: usize>(
    b: &mut CircuitBuilder<F, D>,
    fs: &mut RecursiveChallenger<F, H, D>,
    z: Ext<D>,
    plan: &Plan<Ext<D>>,
    claims: &FriOpeningsTarget<D>,
) -> Terminal<Ext<D>> {
    assert_eq!(D, 2);
    assert_eq!(claims.batches.len(), 2);
    assert_eq!(claims.batches[0].values.len(), 126);
    assert_eq!(claims.batches[1].values.len(), 2);
    let domain: Vec<_> = b"KP/ROTATED/FRI/1"
        .iter()
        .copied()
        .map(F::from_canonical_u8)
        .collect();
    fs.observe_elements(&b.constants(&domain));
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
        let r = b.add_virtual_extension_target();
        let c = crate::plonk::paired::round(b, &mut w, &mut y, r);
        let mut check = b.add_extension(c[0], c[0]);
        check = b.add_extension(check, c[1]);
        check = b.add_extension(check, c[2]);
        b.connect_extension(sum, check);
        fs.observe_extension_elements(&c);
        let actual = fs.get_extension_challenge(b);
        b.connect_extension(r, actual);
        let next = b.mul_add_extension(r, c[2], c[1]);
        sum = b.mul_add_extension(r, next, c[0]);
        point.push(r);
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

    coordinates.extend_from_slice(&point);
    let inv = b.inverse_extension(scale);
    let answer = b.mul_extension(y[0], inv);
    coordinates.push(answer);
    fs.observe_extension_elements(&coordinates);
    let mut weights = vec![inv];
    for &x in &point {
        for i in 0..weights.len() {
            let hi = b.mul_extension(weights[i], x);
            weights[i] = b.sub_extension(weights[i], hi);
            weights.push(hi);
        }
    }
    assert_eq!(weights.len(), 128);
    let rotated = &claims.batches[1].values;
    let first = b.mul_extension(rotated[0], weights[126]);
    let shifted = b.mul_add_extension(rotated[1], weights[127], first);
    Terminal {
        weights,
        values: [b.sub_extension(answer, shifted), shifted],
    }
}
