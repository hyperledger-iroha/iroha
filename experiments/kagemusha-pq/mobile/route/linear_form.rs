//! One exact E-linear query in E × E × K. This is a direct product,
//! with no probabilistic batching or inversion. The two parent slots
//! use separate coordinates. TODO: prove the whole coefficient relation
//! against the seals without supplying private inputs to the verifier.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Value(Pair, Q);

impl Value {
    const ZERO: Self = Self([E::ZERO; 2], Q::ZERO);
    const ONE: Self = Self([E::ONE; 2], Q::ONE);

    fn plus(self, rhs: Self) -> Self {
        Self([self.0[0] + rhs.0[0], self.0[1] + rhs.0[1]], self.1 + rhs.1)
    }

    fn times(self, rhs: Self) -> Self {
        Self([self.0[0] * rhs.0[0], self.0[1] * rhs.0[1]], self.1 * rhs.1)
    }

    fn scale(self, c: E) -> Self {
        let [a, b] = pair(self.1);
        let [a, b] = [a * c, b * c];
        Self(
            self.0.map(|v| v * c),
            QuarticExtension([a.0[0], b.0[0], a.0[1], b.0[1]]),
        )
    }
}

// Tiled powers, low ten bits in a shared table. Accumulate one
// ordered set of four quadratic coordinates, without storing a
// dense 3n-element weight vector or reading individual answers.
const TILE: usize = 1024;
const _: () = assert!(TILE * TILE == LEN && size_of::<Value>() == 64);

fn contract(
    z: Value,
    scale: Value,
    step: Value,
    x: &[F],
    u: &[E],
    v: &[E],
    pads: &[F; 8],
) -> Result<Value> {
    ensure!(
        x.len() == LEN && u.len() == LEN && v.len() == LEN,
        "coefficient bounds"
    );
    let mut power = Value::ONE;
    let weights: Vec<_> = (0..TILE)
        .map(|_| {
            let here = power;
            power = power.times(z);
            here
        })
        .collect();
    let outer: Vec<_> = (0..TILE)
        .scan(Value::ONE, |w, _| {
            let here = *w;
            *w = w.times(power);
            Some(here)
        })
        .collect();

    let total = outer
        .par_iter()
        .enumerate()
        .map(|(i, &factor)| {
            let mut sums = [Value::ZERO; 3];
            for (k, &w) in weights.iter().enumerate() {
                let j = i * TILE + k;
                sums[0] = sums[0].plus(w.scale(E::from(x[j])));
                sums[1] = sums[1].plus(w.scale(-u[j]));
                sums[2] = sums[2].plus(w.scale(-v[j]));
            }
            factor.times(scale.times(sums[0]).plus(sums[1]).plus(step.times(sums[2])))
        })
        .reduce(|| Value::ZERO, Value::plus);
    let mut out = total;
    for j in 0..4 {
        out = out
            .plus(weights[j].scale(E::from(pads[j])))
            .plus(weights[j].times(step).scale(E::from(pads[4 + j])));
    }
    Ok(out)
}

pub(in crate::recursive::whole::gap) fn check(
    s: &Statement,
    ends: Pair,
    tower: &Query,
    x: &[F],
    u: &[E],
    v: &[E],
    pads: &[F; 8],
) -> Result<()> {
    let z = Value(ends, tower.powers[0]);
    let mut g = Value::ONE;
    let mut p = z;
    for &r in &s.point {
        g = g.times(p.scale(E::ONE - r).plus(Value::ONE.scale(r)));
        p = p.times(p);
    }
    let scale = z.times(g);
    let step = z.times(p);
    let rhs = p.scale(s.y);
    ensure!(
        (scale.1, step.1, rhs.1) == (tower.scale, tower.step, tower.rhs),
        "tower weights"
    );
    ensure!(
        contract(z, scale, step, x, u, v, pads)? == rhs,
        "joint coefficient equation"
    );
    Ok(())
}

// Apply the same linear functional to the reductions modulo the common
// quartic. Shift U and V by their cubics once, before evaluation. The
// full table check above and this remainder check have separate inputs.
pub(super) fn constrain(
    b: &mut B,
    active: BoolTarget,
    rows: Rows,
    pads: &[Target; 8],
    ends: [X; 2],
    lanes: [[X; 3]; 2],
    t: Wide,
    [scale, step, rhs]: [Wide; 3],
) {
    let zero = b.zero_extension();
    let mut pair = [zero; 2];
    let mut tower = Wide(zero, zero);
    for j in (0..4).rev() {
        let x = rows[0][j];
        let l = b.convert_to_ext(pads[j]);
        let r = b.convert_to_ext(pads[4 + j]);
        let low = b.sub_extension(l, rows[1][j]);
        let high = b.sub_extension(r, rows[2][j]);
        for i in 0..2 {
            let [a, c, _] = lanes[i];
            let k = b.mul_add_extension(a, x, low);
            let k = b.mul_add_extension(c, high, k);
            pair[i] = b.mul_add_extension(ends[i], pair[i], k);
        }
        let mut k = scale.scale(b, x);
        k.0 = b.add_extension(k.0, low);
        let h = step.scale(b, high);
        k = k.plus(b, h);
        tower = tower.mul(b, t).plus(b, k);
    }
    // Inactive slots have canonical zero pads and zero residues. All
    // four coordinates are checked independently for each active slot.
    let values = [pair[0], pair[1], tower.0, tower.1];
    for (value, target) in values
        .into_iter()
        .zip([lanes[0][2], lanes[1][2], rhs.0, rhs.1])
    {
        let expected = b.scalar_mul_ext(active.target, target);
        b.connect_extension(value, expected);
    }
}

#[test]
fn tiled_matches_three_polynomials() -> Result<()> {
    let z = Value(
        [OMEGA + E::ONE, OMEGA + E::TWO],
        QuarticExtension([F::ONE, F::TWO, F::ONE, F::TWO]),
    );
    let scale = z.times(z);
    let step = scale.times(z);
    let pads = from_fn(|j| F::from_canonical_usize(j + 1));
    let mut x = vec![F::ZERO; LEN];
    let mut u = vec![E::ZERO; LEN];
    let mut v = u.clone();
    for j in [0, 1, 3, TILE - 1, TILE, TILE + 1, LEN / 2, LEN - 1] {
        x[j] = F::from_canonical_usize(5 + j);
        u[j] = E::from(x[j]) + OMEGA;
        v[j] = E::from(x[j]) * OMEGA;
    }
    let actual = contract(z, scale, step, &x, &u, &v, &pads)?;
    let eval = |t: Q| {
        let read = |f: &[E]| f.iter().rev().fold(Q::ZERO, |a, &b| a * t + embed(b));
        let src = x.iter().rev().fold(Q::ZERO, |a, &b| a * t + Q::from(b));
        let pad = |i: usize| super::eval(&from_fn(|j| E::from(pads[i + j])), t);
        t * t * src + pad(0) - read(&u) + t * t * t * (pad(4) - read(&v))
    };
    for i in 0..2 {
        ensure!(embed(actual.0[i]) == eval(embed(z.0[i])));
    }
    ensure!(actual.1 == eval(z.1));
    ensure!(contract(z, scale, step, &x[..LEN - 1], &u, &v, &pads).is_err());
    ensure!(contract(z, scale, step, &x, &u[1..], &v, &pads).is_err());
    ensure!(contract(z, scale, step, &x, &u, &v[1..], &pads).is_err());
    Ok(())
}
