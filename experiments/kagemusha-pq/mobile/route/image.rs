//! Three masked cubics under a precommitted offset. The public
//! linear image can be verified without the coins or private cubics.
//! TODO: prove that the committed cubics are reductions of the sealed
//! input vectors. The image alone does not establish that provenance.
use super::*;
use middle::Map;

pub(in crate::recursive::whole::gap) type Cubics = [[E; 4]; 3];
pub(in crate::recursive::whole::gap) const WIDTH: usize = 24;
const _: () = assert!(WIDTH * 8 == 192 && 4622 + WIDTH * 8 + 48 + 258 == 5120);

fn offsets(coins: &[F; 29], seed: &[F; 28]) -> Residues {
    let mut delta = Residues([[E::ZERO; 4]; 3]);
    // Order the free coordinates X then V, low limb first.
    for i in 0..16 {
        let x = (0..13).fold(coins[i], |x, j| x + coins[16 + j] * seed[i + j]);
        delta.0[2 * (i / 8)][(i % 8) / 2].0[i % 2] = x;
    }
    delta
}

// Map multiplication is in E[T]/M. This forms the third offset from
// the other two, without using y or the private value of U. Thus the
// translation preserves the residual, including for a nonzero residual.
pub(in crate::recursive::whole::gap) fn form(
    point: &[E; BITS],
    ends: Pair,
    tower: &Query,
    raw: &Residues,
    pads: &[F; 8],
    coins: &[F; 29],
    seed: &[F; 28],
) -> Result<Cubics> {
    let m = modulus(ends, tower.powers[0])?;
    let mut delta = offsets(coins, seed);
    let t = [E::ZERO, E::ONE, E::ZERO, E::ZERO];
    let mut a = t;
    let mut power = t;
    for &r in point {
        let w = Map::new(power, m);
        let prod = w.apply(a);
        a = from_fn(|j| r * a[j] + (E::ONE - r) * prod[j]);
        power = w.apply(power);
    }
    let c = Map::new(t, m).apply(power);
    let mut left = Map::new(a, m).apply(delta.0[0]);
    let mut right = Map::new(c, m).apply(delta.0[2]);
    for j in 0..4 {
        delta.0[1][j] = left[j] - right[j] - E::from(pads[j]);
        delta.0[2][j] -= E::from(pads[j + 4]);
    }
    for v in left.iter_mut().chain(&mut right) {
        for f in &mut v.0 {
            f.0.zeroize();
        }
    }
    Ok(from_fn(|i| from_fn(|j| raw.0[i][j] + delta.0[i][j])))
}

// Independent of the quotient arithmetic, private witness and seed
// expansion. Each root uses the original exponent, never a supplied scale.
pub(in crate::recursive::whole::gap) fn verify(
    s: &Statement,
    ends: Pair,
    tower: &Query,
    view: &Cubics,
) -> Result<()> {
    for t in [embed(ends[0]), embed(ends[1]), tower.powers[0]] {
        let [x, u, v] = view.map(|row| eval(&row, t));
        let mut g = Q::ONE;
        for (i, &r) in s.point.iter().enumerate() {
            g *= embed(r) + embed(E::ONE - r) * t.exp_u64(1u64 << i);
        }
        let pivot = t.exp_u64(LEN as u64);
        ensure!(
            t * g * x - u - t * pivot * v == pivot * embed(s.y),
            "public cubic image"
        );
    }
    Ok(())
}

pub(in crate::recursive::whole::gap) struct Targets {
    pub(in crate::recursive::whole::gap) coins: [Target; 29],
    pub(in crate::recursive::whole::gap) seed: [Target; 28],
    pub(in crate::recursive::whole::gap) image: Rows,
}
impl Targets {
    // X and V are free. The second copy of the linear equations fixes U
    // uniquely because a cubic over E is determined by u, v and tau.
    pub(super) fn link(&self, b: &mut B, pads: &[Target; 8], raw: Rows) {
        for i in 0..16 {
            let k = 2 * (i / 8);
            let j = (i % 8) / 2;
            let limb = i % 2;
            let mut acc = b.add(raw[k][j].0[limb], self.coins[i]);
            if k == 2 && limb == 0 {
                acc = b.sub(acc, pads[j + 4]);
            }
            for h in 0..13 {
                acc = b.mul_add(self.coins[16 + h], self.seed[i + h], acc);
            }
            b.connect(acc, self.image[k][j].0[limb]);
        }
    }
}

// Check the exact residual for arbitrary nonzero cubics. In particular,
// translation must preserve a mismatch rather than repair it using y.
#[test]
fn preserves_each_residual_and_toeplitz_order() -> Result<()> {
    let s = Statement {
        public: [F::ZERO; P],
        source: [F::ONE; 8],
        point: block_mask::test_point(),
        y: OMEGA + E::ONE,
    };
    let seed = from_fn(|i| F::from_canonical_usize(i * i + i + 37));
    let coins = from_fn(|i| F::from_canonical_usize(11 * i + 12));
    let pads = from_fn(|i| F::from_canonical_usize(9 * i + 2));
    let q = narrow::Query::derive(&[F::ZERO; P + 28], &s, [F::TWO; 8], seed)?;
    let mut raw = Residues(from_fn(|i| {
        from_fn(|j| E::from(coins[i * 4 + j]) + OMEGA * E::from(pads[j]))
    }));
    let view = q.make_image(&s, &raw, &pads, &coins)?;
    let mut pad = [F::ZERO; 16];
    for (j, b) in coins[16..].iter().enumerate() {
        for (out, &w) in pad.iter_mut().zip(&seed[j..]) {
            *out += *b * w;
        }
    }
    for (i, &x) in pad.iter().enumerate() {
        let d = view[2 * (i / 8)][(i % 8) / 2] - raw.0[2 * (i / 8)][(i % 8) / 2];
        let adjustment = if i >= 8 && i % 2 == 0 {
            pads[i / 2]
        } else {
            F::ZERO
        };
        ensure!(d.0[i % 2] + adjustment == coins[i] + x, "Toeplitz order");
    }
    for j in 0..4 {
        raw.0[1][j] -= E::from(pads[j]);
        raw.0[2][j] -= E::from(pads[4 + j]);
    }
    let [u, v] = q.endpoints();
    for t in [embed(u), embed(v), q.extra.powers[0]] {
        let residual = |rows: &Cubics| {
            let [x, l, h] = rows.map(|row| eval(&row, t));
            let mut g = Q::ONE;
            let mut z = t;
            for &r in &s.point {
                g *= embed(r) + embed(E::ONE - r) * z;
                z *= z;
            }
            t * g * x - l - t * z * h - z * embed(s.y)
        };
        ensure!(residual(&view) == residual(&raw.0));
    }
    ensure!(q.verify_image(&s, &view).is_err());
    Ok(())
}
