//! Reduce the ten functional evaluations to one masked linear opening.
//! The parent still authenticates its source via every packed residue check.
//! TODO: replace that authentication layer with a succinct hiding PCS.
//! The conditional rank test does not give privacy for the outer transcript.
use super::*;

pub(super) const TAG: &[u8] = b"KP/PADDED/COLUMN/1";
pub(super) const SIZE: usize = 128;
pub(super) const MASK: usize = 36;
const LOG: usize = 7;
const MSG: usize = 1 + 2 * LOG;
type Vector = [E; SIZE];

pub(super) fn index(j: usize) -> usize {
    (45 * j + 17) % SIZE
}

fn seed(c: &mut Fs, plan: &tensor::Plan<E>) -> Result<(Vector, E)> {
    for &b in TAG {
        c.observe_element(F::from_canonical_u8(b));
    }
    let mut w = [E::ZERO; SIZE];
    let mut sum = E::ZERO;
    for (i, value) in plan.values().into_iter().enumerate() {
        let a = c.get_extension_challenge::<2>();
        ensure!(a != E::ZERO);
        let (batch, start, row) = plan.functional(i);
        let at = 126 * batch + start;
        for (dst, &r) in w[at..at + row.len()].iter_mut().zip(row) {
            *dst += a * r;
        }
        sum += a * value;
    }
    Ok((w, sum))
}

fn pair(w: &[E], y: &[E]) -> [E; 2] {
    let mut a = E::ZERO;
    let mut b = E::ZERO;
    for (w, y) in w.chunks_exact(2).zip(y.chunks_exact(2)) {
        a += w[0] * y[0];
        b += (w[1] - w[0]) * (y[1] - y[0]);
    }
    [a, b]
}

fn fold(x: &mut [E], r: E) {
    for i in 0..x.len() / 2 {
        x[i] = x[i * 2] + r * (x[i * 2 + 1] - x[i * 2]);
    }
}

fn dot(w: &[E], y: &[E]) -> E {
    w.iter().zip(y).map(|(&u, &v)| u * v).sum()
}

/// This inner reduction has 15 quadratic messages. Its terminal is derived,
/// never read as an independent value. The closure either samples a live
/// challenge or replays a fixed one for the conditional linear map.
fn messages(
    mut w: Vector,
    mut y: Vector,
    m: &[E],
    mut challenge: impl FnMut(usize, &[E]) -> E,
) -> [E; MSG] {
    let mut out = [E::ZERO; MSG];
    let mut pad = [E::ZERO; SIZE];
    for (j, &v) in m.iter().enumerate() {
        pad[index(j)] = v;
    }
    out[0] = dot(&w, &pad);
    let t = challenge(0, &out[..1]);
    for i in 0..SIZE {
        y[i] += t * (pad[i] - y[i]);
    }
    // Use the normalized first-round identity. The verifier excludes t=1.
    for i in 0..LOG {
        let n = SIZE >> i;
        let j = 1 + 2 * i;
        out[j..j + 2].copy_from_slice(&pair(&w[..n], &y[..n]));
        let r = challenge(i + 1, &out[j..j + 2]);
        fold(&mut w[..n], r);
        fold(&mut y[..n], r);
    }
    out
}

/// Read only the aggregated functional, its claimed value and the 15
/// messages. Return exactly one required evaluation at the eight challenges.
fn terminal(c: &mut Fs, mut w: Vector, sum: E, g: &[E; MSG]) -> Result<([E; LOG + 1], E)> {
    c.observe_extension_elements::<2>(&g[..1]);
    let mut r = [E::ZERO; LOG + 1];
    r[0] = c.get_extension_challenge::<2>();
    ensure!(r[0] != E::ZERO && r[0] != E::ONE);
    let mut value = sum + r[0] * (g[0] - sum);
    for (i, chunk) in g[1..].chunks_exact(2).enumerate() {
        let a = chunk[0];
        let b = chunk[1];
        let linear = value - a.double() - b;
        c.observe_extension_elements::<2>(chunk);
        let q = c.get_extension_challenge::<2>();
        value = a + q * (linear + q * b);
        fold(&mut w[..SIZE >> i], q);
        r[i + 1] = q;
    }
    ensure!(w[0] != E::ZERO);
    let answer = value / w[0];
    c.observe_extension_elements::<2>(&[answer]);
    Ok((r, answer))
}

/// Transpose the terminal back to the authenticated coefficients. This
/// computation shares neither the prover's folding loop nor its pair order.
fn evaluate(r: &[E; LOG + 1], y: &Vector, m: &[E]) -> E {
    let mut weight = [E::ONE; SIZE];
    for (i, v) in weight.iter_mut().enumerate() {
        for (j, &x) in r[1..].iter().enumerate() {
            *v *= if (i >> j) & 1 == 0 { E::ONE - x } else { x };
        }
    }
    let mask: E = m
        .iter()
        .enumerate()
        .map(|(j, &v)| weight[index(j)] * v)
        .sum();
    let value = dot(&weight, y);
    value + r[0] * (mask - value)
}

pub(super) fn bind(c: &mut Fs, plan: &tensor::Plan<E>, claims: &[E]) -> Result<()> {
    let (w, sum) = seed(c, plan)?;
    let y: Vector = claims[..SIZE].try_into()?;
    let masks = &claims[SIZE..SIZE + MASK];
    let mut prover = c.clone();
    let g = messages(w, y, masks, |_, msg| {
        prover.observe_extension_elements::<2>(msg);
        prover.get_extension_challenge::<2>()
    });
    let (r, v) = terminal(c, w, sum, &g)?;
    ensure!(v == evaluate(&r, &y, masks), "blinded column evaluation");
    let (mask, both) = check_image(w, r);
    eprintln!("column_mask_image={mask} equal_sum_image={both}");
    Ok(())
}

// Diagnostic only. No acceptance rule depends on the host's rank computation.
// A basis of the mask image must also span all equal-sum differences for the
// fixed-challenge messages to be simulatable from the aggregate alone.
fn check_image(w: Vector, r: [E; LOG + 1]) -> (usize, usize) {
    let pivot = w
        .iter()
        .position(|&x| x != E::ZERO)
        .expect("nonzero terminal weight");
    let inverse = w[pivot].inverse();
    let mut rows = [[E::ZERO; MSG]; MSG];
    let mut rank = 0;
    let mut before = 0;
    for j in 0..MASK + SIZE {
        if j == MASK {
            before = rank;
        }
        let mut y = [E::ZERO; SIZE];
        let mut pad = [E::ZERO; MASK];
        if j < MASK {
            pad[j] = E::ONE;
        } else {
            y[j - MASK] = E::ONE;
            y[pivot] -= w[j - MASK] * inverse;
        }
        let mut obs = messages(w, y, &pad, |i, _| r[i]);
        for i in 0..MSG {
            if obs[i] == E::ZERO {
                continue;
            }
            if rows[i][i] == E::ZERO {
                let inv = obs[i].inverse();
                for v in &mut obs[i..] {
                    *v *= inv;
                }
                rows[i] = obs;
                rank += 1;
                break;
            }
            let a = obs[i];
            for k in i..MSG {
                obs[k] -= a * rows[i][k];
            }
        }
    }
    (before, rank)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(i: usize) -> E {
        let a = F::from_canonical_usize(i + 23);
        QuadraticExtension([a.exp_u64(5), a.exp_u64(9)])
    }

    #[test]
    fn messages_bind_the_full_fold_and_one_terminal() -> Result<()> {
        let w: Vector = std::array::from_fn(|i| sample(101 * i));
        let y: Vector = std::array::from_fn(|i| sample(17 * i + 4));
        let m: [E; MASK] = std::array::from_fn(|i| sample(3 * i + 12));
        let total = dot(&w, &y);
        let mut p = Fs::new();
        let g = messages(w, y, &m, |_, part| {
            p.observe_extension_elements::<2>(part);
            p.get_extension_challenge::<2>()
        });
        let (r, value) = terminal(&mut Fs::new(), w, total, &g)?;
        assert_eq!(value, evaluate(&r, &y, &m));
        let mut points = std::collections::BTreeSet::new();
        for i in 0..MASK {
            assert!(points.insert(index(i)));
            let mut changed = m;
            changed[i] += E::ONE;
            assert_ne!(value, evaluate(&r, &y, &changed));
        }
        for i in 0..SIZE {
            let mut other = y;
            other[i] += E::ONE;
            assert_ne!(value, evaluate(&r, &other, &m));
        }
        for i in 0..MSG {
            let mut bad = g;
            bad[i] += E::ONE;
            let (rr, t) = terminal(&mut Fs::new(), w, total, &bad)?;
            assert_ne!(t, evaluate(&rr, &y, &m));
        }
        let (mask, both) = check_image(w, r);
        assert_eq!(mask, both);
        assert!(mask > 0);
        assert!(terminal(&mut Fs::new(), [E::ZERO; SIZE], total, &g).is_err());
        Ok(())
    }

    #[test]
    fn conditional_images_compare_subspaces_and_handle_dependent_rows() {
        let mut w = [E::ZERO; SIZE];
        w[0] = E::ONE;
        let r = [sample(2); LOG + 1];
        let (mask, both) = check_image(w, r);
        assert!(both >= mask && both <= MSG);
        let (mask, both) = check_image(w, [E::ZERO; LOG + 1]);
        assert!(both > mask);
    }
}
