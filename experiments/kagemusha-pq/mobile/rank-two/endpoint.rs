//! Reduce the local and shifted equations together, across all three
//! commitment deadlines. No per-phase sum is revealed.
//! TODO: prove transcript hiding and recursive soundness with the terminal PCS.
use super::*;
use linear::{Arithmetic, Coins, Functional, SENT};

const COLUMNS: usize = 128;
pub(super) const WORDS: usize = 15;
type Rows<T> = [Vec<T>; 2];

fn begin<A: Arithmetic>(c: &mut A, f: &Functional<A::T>, y: &[A::T]) -> Result<(Rows<A::T>, A::T)> {
    let tag = b"KP/RANK/TWO/1"
        .iter()
        .map(|&x| c.constant(F::from_canonical_u8(x)))
        .collect::<Vec<_>>();
    c.absorb(&tag);
    let eta = c.sample(2);
    let nz = c.mul(eta[0], eta[1]);
    c.inverse(nz)?;
    let zero = c.constant(F::ZERO);
    let mut w = f.weights.to_vec();
    w.resize(COLUMNS, zero);
    let mut v = vec![zero; COLUMNS];
    v[100..102].copy_from_slice(&eta);
    let tmp = c.mac(eta[0], y[100], f.rhs);
    let s = c.mac(eta[1], y[101], tmp);
    Ok(([w, v], s))
}
fn fold<A: Arithmetic>(c: &mut A, x: A::T, row: &mut Vec<A::T>) {
    let n = row.len() / 2;
    for i in 0..n {
        let delta = c.sub(row[2 * i + 1], row[2 * i]);
        row[i] = c.mac(delta, x, row[2 * i]);
    }
    row.truncate(n);
}
fn challenge<A: Arithmetic>(c: &mut A, m: &[A::T]) -> A::T {
    c.absorb(m);
    c.sample(1)[0]
}
fn dot(a: &Rows<E>, b: &Rows<E>) -> E {
    a.iter()
        .zip(b)
        .flat_map(|(x, y)| x.iter().zip(y))
        .map(|(&x, &y)| x * y)
        .sum()
}

/// The two masks at a column are evaluations of one fresh base polynomial.
/// Distinct conjugacy classes are checked before the reduction.
pub(super) fn prove(
    c: &Fs,
    k: Coins<E>,
    f: &Functional<E>,
    y: &mut Vec<E>,
    polys: &[&[F]],
) -> Result<()> {
    let mut c = c.clone();
    let (mut weights, s) = begin(&mut c, f, y)?;
    let mut values: Rows<E> = std::array::from_fn(|_| vec![E::ZERO; 2 * COLUMNS]);
    let evals: Vec<_> = polys
        .par_iter()
        .enumerate()
        .skip(12)
        .map(|(g, p)| {
            let mut pair = [[E::ZERO; 4]; 2];
            for (v, x) in pair.iter_mut().zip([k.z, k.next]) {
                for row in p.as_chunks::<4>().0.iter().rev() {
                    for (dst, &a) in v.iter_mut().zip(row) {
                        *dst = *dst * x + E::from(a);
                    }
                }
            }
            (g, pair)
        })
        .collect();
    let mut seen = [false; 2 * COLUMNS];
    for (g, pair) in evals {
        for (j, l) in lanes(g).into_iter().enumerate() {
            if let table::Lane::Value(i) = l {
                ensure!(!seen[i]);
                seen[i] = true;
                for (v, eval) in values.iter_mut().zip(pair) {
                    v[i] = eval[j];
                }
            }
        }
    }
    ensure!(
        seen.iter()
            .enumerate()
            .all(|(i, &ok)| ok == ((47..126).contains(&i) || i >= 128))
    );
    let masks = values.each_mut().map(|v| v.split_off(COLUMNS));
    ensure!(dot(&weights, &values) == s, "local and shifted sum");
    let d = dot(&weights, &masks);
    y.push(d);
    let tau = challenge(&mut c, &[d]);
    ensure!(tau != E::ZERO && tau != E::ONE);
    for (v, m) in values.iter_mut().zip(masks) {
        for (a, b) in v.iter_mut().zip(m) {
            *a += tau * (b - *a);
        }
    }
    let mut running = s + tau * (d - s);
    for _ in 0..7 {
        let mut a = E::ZERO;
        let mut q = E::ZERO;
        for (w, v) in weights.iter().zip(&values) {
            for (p, t) in w.as_chunks::<2>().0.iter().zip(v.as_chunks::<2>().0) {
                a += p[0] * t[0];
                q += (p[1] - p[0]) * (t[1] - t[0]);
            }
        }
        y.extend([a, q]);
        let r = challenge(&mut c, &[a, q]);
        running = a + r * (running - a - a - q + r * q);
        for v in weights.iter_mut().chain(&mut values) {
            fold(&mut c, r, v);
        }
        ensure!(dot(&weights, &values) == running);
    }
    Ok(())
}

/// A single opening of the projected column polynomial, at two points
/// with one weighted answer. Both instances use the same seven axes.
pub(super) struct Terminal<T> {
    pub coeff: Vec<T>,
    pub u: T,
    pub v: T,
    pub answer: T,
}
pub(super) fn bind<A: Arithmetic>(
    c: &mut A,
    f: &Functional<A::T>,
    y: &[A::T],
) -> Result<Terminal<A::T>> {
    ensure!(y.len() >= SENT + WORDS);
    let (mut weights, s) = begin(c, f, y)?;
    let d = y[SENT];
    let tau = challenge(c, &[d]);
    let one = c.constant(F::ONE);
    let comp = c.sub(one, tau);
    let nz = c.mul(tau, comp);
    c.inverse(nz)?;
    let delta = c.sub(d, s);
    let mut answer = c.mac(tau, delta, s);
    let mut coeff = vec![one];
    for m in y[SENT + 1..SENT + WORDS].as_chunks::<2>().0 {
        let [a, q] = *m;
        let r = challenge(c, m);
        let twice = c.add(a, a);
        let tmp = c.sub(answer, twice);
        let b = c.sub(tmp, q);
        let w = c.mac(r, q, b);
        answer = c.mac(r, w, a);
        for v in &mut weights {
            fold(c, r, v);
        }
        for i in 0..coeff.len() {
            let hi = c.mul(r, coeff[i]);
            coeff[i] = c.sub(coeff[i], hi);
            coeff.push(hi);
        }
    }
    for i in 0..COLUMNS {
        let hi = c.mul(tau, coeff[i]);
        coeff[i] = c.sub(coeff[i], hi);
        coeff.push(hi);
    }
    let [u, v] = weights.map(|w| w[0]);
    let nz = c.mul(u, v);
    c.inverse(nz)?;
    Ok(Terminal {
        coeff,
        u,
        v,
        answer,
    })
}

/// For R=C mod (X^4-z)(X^4-gz), project X^3 at each of the two points.
/// The aggregate supplies exactly the missing R3. All seven other
/// coefficients are absorbed before the degree guards are sampled.
pub(super) fn residue<A: Arithmetic>(
    c: &mut A,
    k: Coins<A::T>,
    t: &Terminal<A::T>,
    low: &[A::T],
) -> Result<[A::T; 8]> {
    ensure!(low.len() == 7);
    let [a, b, d, e, h, i, j] = std::array::from_fn(|l| low[l]);
    c.absorb(low);
    let sum = c.add(t.u, t.v);
    let inv = c.inverse(sum)?;
    let first = c.mul(k.z, t.u);
    let second = c.mac(k.next, t.v, first);
    let term = c.mul(second, j);
    let rest = c.sub(t.answer, term);
    let r3 = c.mul(rest, inv);
    Ok([a, b, d, r3, e, h, i, j])
}

#[cfg(test)]
mod tests {
    use super::*;
    use plonky2::field::types::Sample;
    use rand::{SeedableRng, rngs::ChaCha20Rng};

    #[test]
    fn projected_terminal_accepts_exactly_the_joint_identity() -> Result<()> {
        let mut rng = ChaCha20Rng::from_seed([0x47; 32]);
        let k = Coins::native(
            E::sample(&mut rng),
            &[F::ONE; 2],
            &[F::ONE; 2],
            &[F::ONE; 2],
        );
        let mut polys = vec![vec![F::ZERO; D]; GROUPS];
        let mut known = [[E::ZERO; 256]; 2];
        // Give every source a distinct constant, linear term and top term.
        // Compute the two projected results without using the packed quotient.
        for (g, p) in polys.iter_mut().enumerate().skip(12) {
            for (l, which) in lanes(g).into_iter().enumerate() {
                for i in [0, 1, N - 1] {
                    if which == table::Lane::Pad {
                        continue;
                    }
                    let a = F::sample(&mut rng);
                    p[4 * i + l] = a;
                    if let table::Lane::Value(j) = which {
                        for (v, x) in known.iter_mut().zip([k.z, k.next]) {
                            v[j] += E::from(a) * x.exp_u64(i as u64);
                        }
                    }
                }
            }
        }
        let mut weights = std::array::from_fn(|_| E::sample(&mut rng));
        weights[..47].fill(E::ZERO);
        let rhs = weights.iter().zip(known[0]).map(|(&w, v)| w * v).sum();
        let f = Functional {
            weights,
            rhs,
            targets: [E::ZERO; 10],
        };
        let mut msg = vec![E::ZERO; SENT];
        msg[100..102].copy_from_slice(&known[1][100..102]);
        let initial = Fs::new();
        let columns = polys.iter().map(Vec::as_slice).collect::<Vec<_>>();
        prove(&initial, k, &f, &mut msg, &columns)?;
        assert_eq!(msg.len(), SENT + WORDS);
        let check = |y: &[E]| -> Result<()> {
            let mut c = initial.clone();
            let t = bind(&mut c, &f, y)?;
            let [a, b] = known
                .each_ref()
                .map(|v| t.coeff.iter().zip(v).map(|(&x, &y)| x * y).sum::<E>());
            ensure!(t.answer == a * t.u + b * t.v);
            let source = opening::transpose(&t.coeff, E::ZERO);
            let (r, _) = opening::quotient(&columns[12..], [k.z, k.next], &source);
            let low = [r[0], r[1], r[2], r[4], r[5], r[6], r[7]];
            ensure!(residue(&mut c, k, &t, &low)? == r);
            let bad = Terminal {
                u: t.u,
                v: -t.u,
                ..t
            };
            ensure!(residue(&mut c, k, &bad, &low).is_err());
            Ok(())
        };
        check(&msg)?;
        for i in [100, 101].into_iter().chain(SENT..msg.len()) {
            for j in 0..2 {
                msg[i].0[j] += F::ONE;
                assert!(check(&msg).is_err());
                msg[i].0[j] -= F::ONE;
            }
        }
        assert!(check(&msg[..msg.len() - 1]).is_err());
        check(&msg)
    }
}
